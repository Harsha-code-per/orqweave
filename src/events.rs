use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum Event {
    Started,
    OutputDelta { text: String },
    Completed,
    Failed { message: String },
    Cancelled { message: String },
}

impl Event {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed { .. } | Self::Cancelled { .. }
        )
    }
}

#[derive(Serialize)]
pub struct SequencedEvent<'a> {
    schema_version: u8,
    sequence: usize,
    #[serde(flatten)]
    event: &'a Event,
}

impl<'a> SequencedEvent<'a> {
    pub fn new(sequence: usize, event: &'a Event) -> Self {
        Self {
            schema_version: 1,
            sequence,
            event,
        }
    }
}
