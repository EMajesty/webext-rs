use crate::manager::ExtensionManager;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use webext_core::api::dnr::{DnrEngine, ModifyHeaderInfo, RuleActionType};
use webext_core::api::web_request::{
    HttpHeader, ResourceType, WebRequestDetails, WebRequestStage,
};
use webext_core::{FrameId, TabId, WebExtError, WebExtResult};
use webext_host::BrowserHost;

static NEXT_NET_REQ_ID: AtomicU64 = AtomicU64::new(1);

/// Outgoing HTTP request passed into [`HttpNetworkPipeline`].
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<HttpHeader>,
    pub body: Vec<u8>,
    pub resource_type: ResourceType,
    pub tab_id: TabId,
    pub frame_id: FrameId,
    pub initiator: Option<String>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>, resource_type: ResourceType) -> Self {
        Self {
            method: "GET".into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            resource_type,
            tab_id: TabId(1),
            frame_id: FrameId::TOP_LEVEL,
            initiator: None,
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push(HttpHeader {
            name: name.into(),
            value: Some(value.into()),
            binary_value: None,
        });
        self
    }

    pub fn with_tab(mut self, tab_id: TabId) -> Self {
        self.tab_id = tab_id;
        self
    }

    pub fn with_initiator(mut self, initiator: impl Into<String>) -> Self {
        self.initiator = Some(initiator.into());
        self
    }
}

/// Incoming HTTP response returned from the origin server and processed by response hooks.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status_code: u16,
    pub reason: String,
    pub headers: Vec<HttpHeader>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .and_then(|h| h.value.as_deref())
    }
}

/// Decision produced before sending an HTTP request onto the wire.
#[derive(Debug, Clone)]
pub enum BeforeRequestDecision {
    Blocked {
        reason: String,
    },
    Redirected {
        url: String,
    },
    Proceed {
        request_id: String,
        request: HttpRequest,
        dnr_response_headers: Vec<ModifyHeaderInfo>,
    },
}

/// Final outcome of executing a real HTTP/1.1 request through the WebExtension network pipeline.
#[derive(Debug, Clone)]
pub enum HttpFetchOutcome {
    Blocked { reason: String },
    Redirected { url: String },
    Response(HttpResponse),
}

/// Unified network interception pipeline executing MV3 `declarativeNetRequest` rules AND
/// MV2/MV3 `webRequest` blocking/header listeners against real HTTP requests and responses.
pub struct HttpNetworkPipeline;

impl HttpNetworkPipeline {
    /// Runs DNR + `webRequest.onBeforeRequest` + `webRequest.onBeforeSendHeaders` + `onSendHeaders`
    /// before any bytes are sent over the network.
    pub async fn intercept_before_request<H: BrowserHost>(
        manager: &ExtensionManager<H>,
        mut req: HttpRequest,
    ) -> WebExtResult<BeforeRequestDecision> {
        let request_id = format!("net-{}", NEXT_NET_REQ_ID.fetch_add(1, Ordering::Relaxed));
        let now_ms = manager.host().runtime().now_ms();
        let mut details = WebRequestDetails {
            request_id: request_id.clone(),
            url: req.url.clone(),
            method: req.method.clone(),
            frame_id: req.frame_id,
            parent_frame_id: FrameId(-1),
            tab_id: req.tab_id,
            resource_type: req.resource_type,
            time_stamp: now_ms,
            initiator: req.initiator.clone(),
            status_code: None,
            request_headers: Some(req.headers.clone()),
            response_headers: None,
        };

        // 1. MV3 declarativeNetRequest evaluation
        let dnr = manager.evaluate_dnr_full(&details);
        if let Some(primary) = &dnr.primary_action {
            match primary.action.action_type {
                RuleActionType::Block => {
                    return Ok(BeforeRequestDecision::Blocked {
                        reason: format!(
                            "blocked by DNR rule {} ({})",
                            primary.rule_id.0, primary.extension_id
                        ),
                    });
                }
                RuleActionType::Redirect | RuleActionType::UpgradeScheme => {
                    if let Some(target) = &primary.resolved_redirect_url {
                        return Ok(BeforeRequestDecision::Redirected {
                            url: target.clone(),
                        });
                    }
                }
                RuleActionType::Allow
                | RuleActionType::AllowAllRequests
                | RuleActionType::ModifyHeaders => {}
            }
        }
        if !dnr.request_headers.is_empty() {
            DnrEngine::apply_header_modifications(&mut req.headers, &dnr.request_headers);
            details.request_headers = Some(req.headers.clone());
        }

        // 2. MV2/MV3 webRequest.onBeforeRequest
        let before_resp = manager
            .dispatch_web_request(WebRequestStage::OnBeforeRequest, &details)
            .await?;
        if before_resp.cancel {
            return Ok(BeforeRequestDecision::Blocked {
                reason: "canceled by webRequest.onBeforeRequest".into(),
            });
        }
        if let Some(redir) = before_resp.redirect_url {
            return Ok(BeforeRequestDecision::Redirected { url: redir });
        }

        // 3. MV2/MV3 webRequest.onBeforeSendHeaders
        let hdr_resp = manager
            .dispatch_web_request(WebRequestStage::OnBeforeSendHeaders, &details)
            .await?;
        if hdr_resp.cancel {
            return Ok(BeforeRequestDecision::Blocked {
                reason: "canceled by webRequest.onBeforeSendHeaders".into(),
            });
        }
        if let Some(mutated) = hdr_resp.request_headers {
            req.headers = mutated;
            details.request_headers = Some(req.headers.clone());
        }

        // 4. Non-blocking notification: webRequest.onSendHeaders
        let _ = manager
            .dispatch_web_request(WebRequestStage::OnSendHeaders, &details)
            .await;

        Ok(BeforeRequestDecision::Proceed {
            request_id,
            request: req,
            dnr_response_headers: dnr.response_headers,
        })
    }

    /// Runs DNR response `ModifyHeaders` + `webRequest.onHeadersReceived` + `webRequest.onCompleted`
    /// on an HTTP response received from the origin server.
    pub async fn intercept_response<H: BrowserHost>(
        manager: &ExtensionManager<H>,
        request_id: &str,
        req: &HttpRequest,
        mut response: HttpResponse,
        dnr_response_headers: &[ModifyHeaderInfo],
    ) -> WebExtResult<HttpFetchOutcome> {
        if !dnr_response_headers.is_empty() {
            DnrEngine::apply_header_modifications(&mut response.headers, dnr_response_headers);
        }

        let details = WebRequestDetails {
            request_id: request_id.to_owned(),
            url: req.url.clone(),
            method: req.method.clone(),
            frame_id: req.frame_id,
            parent_frame_id: FrameId(-1),
            tab_id: req.tab_id,
            resource_type: req.resource_type,
            time_stamp: manager.host().runtime().now_ms(),
            initiator: req.initiator.clone(),
            status_code: Some(response.status_code),
            request_headers: Some(req.headers.clone()),
            response_headers: Some(response.headers.clone()),
        };

        let resp_decision = manager
            .dispatch_web_request(WebRequestStage::OnHeadersReceived, &details)
            .await?;
        if resp_decision.cancel {
            return Ok(HttpFetchOutcome::Blocked {
                reason: "canceled by webRequest.onHeadersReceived".into(),
            });
        }
        if let Some(redir) = resp_decision.redirect_url {
            return Ok(HttpFetchOutcome::Redirected { url: redir });
        }
        if let Some(mutated) = resp_decision.response_headers {
            response.headers = mutated;
        }

        let mut completed_details = details;
        completed_details.response_headers = Some(response.headers.clone());
        let _ = manager
            .dispatch_web_request(WebRequestStage::OnCompleted, &completed_details)
            .await;

        Ok(HttpFetchOutcome::Response(response))
    }

    /// Executes a real HTTP/1.1 request over TCP (`http://`) through the full WebExtension
    /// DNR + `webRequest` interception pipeline.
    pub async fn execute_http1_request<H: BrowserHost>(
        manager: &ExtensionManager<H>,
        req: HttpRequest,
    ) -> WebExtResult<HttpFetchOutcome> {
        let (request_id, final_req, dnr_resp_hdrs) =
            match Self::intercept_before_request(manager, req).await? {
                BeforeRequestDecision::Blocked { reason } => {
                    return Ok(HttpFetchOutcome::Blocked { reason });
                }
                BeforeRequestDecision::Redirected { url } => {
                    return Ok(HttpFetchOutcome::Redirected { url });
                }
                BeforeRequestDecision::Proceed {
                    request_id,
                    request,
                    dnr_response_headers,
                } => (request_id, request, dnr_response_headers),
            };

        let raw_resp = send_http1_wire(&final_req)?;
        Self::intercept_response(manager, &request_id, &final_req, raw_resp, &dnr_resp_hdrs).await
    }
}

fn send_http1_wire(req: &HttpRequest) -> WebExtResult<HttpResponse> {
    let parsed = url::Url::parse(&req.url)
        .map_err(|e| WebExtError::HostError(format!("invalid HTTP URL '{}': {e}", req.url)))?;
    if parsed.scheme() != "http" {
        return Err(WebExtError::HostError(format!(
            "execute_http1_request only supports plain 'http://' URLs (got '{}')",
            parsed.scheme()
        )));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| WebExtError::HostError("HTTP URL missing host".into()))?;
    let port = parsed.port().unwrap_or(80);
    let addr = format!("{host}:{port}");

    let mut stream = TcpStream::connect(&addr)
        .map_err(|e| WebExtError::HostError(format!("TCP connect to '{addr}' failed: {e}")))?;

    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };

    let mut wire = format!("{} {} HTTP/1.1\r\n", req.method, path_and_query);
    let has_host = req
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("host"));
    if !has_host {
        if port == 80 {
            wire.push_str(&format!("Host: {host}\r\n"));
        } else {
            wire.push_str(&format!("Host: {host}:{port}\r\n"));
        }
    }
    let has_conn = req
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("connection"));
    if !has_conn {
        wire.push_str("Connection: close\r\n");
    }
    if !req.body.is_empty()
        && !req
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("content-length"))
    {
        wire.push_str(&format!("Content-Length: {}\r\n", req.body.len()));
    }
    for h in &req.headers {
        if let Some(val) = &h.value {
            wire.push_str(&format!("{}: {}\r\n", h.name, val));
        }
    }
    wire.push_str("\r\n");

    stream
        .write_all(wire.as_bytes())
        .and_then(|_| stream.write_all(&req.body))
        .and_then(|_| stream.flush())
        .map_err(|e| WebExtError::HostError(format!("HTTP write failed: {e}")))?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| WebExtError::HostError(format!("HTTP status read failed: {e}")))?;
    let mut parts = status_line.trim_end().splitn(3, ' ');
    let _version = parts.next();
    let status_code: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| WebExtError::HostError(format!("invalid HTTP status line: {status_line}")))?;
    let reason = parts.next().unwrap_or("").to_owned();

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| WebExtError::HostError(format!("HTTP header read failed: {e}")))?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.trim_end().split_once(':') {
            headers.push(HttpHeader {
                name: k.trim().to_owned(),
                value: Some(v.trim().to_owned()),
                binary_value: None,
            });
        }
    }

    let mut body = Vec::new();
    reader
        .read_to_end(&mut body)
        .map_err(|e| WebExtError::HostError(format!("HTTP body read failed: {e}")))?;

    Ok(HttpResponse {
        status_code,
        reason,
        headers,
        body,
    })
}
