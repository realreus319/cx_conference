use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageWorkerCompareOutput {
    pub score: f64,
    #[serde(skip_serializing, skip_deserializing)]
    pub blob: Vec<u8>,
    pub spent_time: u128,
    pub width: u32,
    pub height: u32,
    pub grid: Option<Vec<Vec<i32>>>,
    pub is_extended: Option<bool>,
}
