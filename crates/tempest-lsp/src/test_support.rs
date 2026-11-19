//! Scripted protocol peer for tests, over real asynchronous in-memory pipes.
use crate::framing::{FrameReader, write_frame};
use serde_json::Value;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};

pub enum Step {
    Expect(Value),
    Send(Value),
}
pub struct FakeServer {
    reader: FrameReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
}
impl FakeServer {
    pub fn pair() -> (DuplexStream, Self) {
        let (client, server) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(server);
        (
            client,
            Self {
                reader: FrameReader::new(reader),
                writer,
            },
        )
    }
    pub async fn receive(&mut self) -> Result<Option<Value>, String> {
        self.reader
            .read_frame()
            .await
            .map_err(|e| e.to_string())?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| e.to_string()))
            .transpose()
    }
    pub async fn send(&mut self, message: Value) -> Result<(), String> {
        write_frame(&mut self.writer, &serde_json::to_vec(&message).unwrap())
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn run(mut self, steps: Vec<Step>) -> Result<(), String> {
        for step in steps {
            match step {
                Step::Expect(expected) => {
                    let actual = self.receive().await?;
                    if actual.as_ref() != Some(&expected) {
                        return Err(format!("expected {expected}, received {actual:?}"));
                    }
                }
                Step::Send(message) => self.send(message).await?,
            }
        }
        Ok(())
    }
}
