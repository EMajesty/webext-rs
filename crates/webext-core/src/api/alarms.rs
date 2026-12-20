use serde::{Deserialize, Serialize};

/// Scheduled extension alarm (`alarms.Alarm`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Alarm {
    pub name: String,
    /// Scheduled firing timestamp in milliseconds since Unix epoch.
    pub scheduled_time: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period_in_minutes: Option<f64>,
}

/// Parameters passed to `alarms.create(name, alarmInfo)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlarmCreateInfo {
    #[serde(default)]
    pub when: Option<f64>,
    #[serde(default)]
    pub delay_in_minutes: Option<f64>,
    #[serde(default)]
    pub period_in_minutes: Option<f64>,
}
