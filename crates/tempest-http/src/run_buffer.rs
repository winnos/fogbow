use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex},
};

use bytes::Bytes;
use tokio::sync::{Notify, mpsc};

use crate::{EVENT_CAPACITY, Event, HttpError, RunEvent};

const SPILL_CAPACITY: u64 = 16 * 1024 * 1024;

pub(crate) struct RunOutput {
    sender: mpsc::UnboundedSender<Queued>,
    body: Option<Arc<BodyPipe>>,
}

pub(crate) struct RunInput {
    receiver: mpsc::UnboundedReceiver<Queued>,
    body: Option<Arc<BodyPipe>>,
}

enum Queued {
    Event(RunEvent),
    Body(Arc<BodyPipe>),
}

pub(crate) fn channel() -> (RunOutput, RunInput) {
    let (sender, receiver) = mpsc::unbounded_channel();
    (
        RunOutput { sender, body: None },
        RunInput {
            receiver,
            body: None,
        },
    )
}

impl RunOutput {
    pub(crate) fn event(&mut self, event: RunEvent) -> Result<(), HttpError> {
        self.finish_body();
        self.send(Queued::Event(event))
    }

    pub(crate) fn transport(&mut self, event: Event) -> Result<(), HttpError> {
        let Event::Body(chunk) = event else {
            return self.event(RunEvent::Exchange(event));
        };
        if self.sender.is_closed() {
            return Err(HttpError::Cancelled);
        }
        if self.body.is_none() {
            let body = Arc::new(BodyPipe::default());
            self.send(Queued::Body(body.clone()))?;
            self.body = Some(body);
        }
        self.body.as_ref().unwrap().write(chunk)
    }

    fn send(&self, event: Queued) -> Result<(), HttpError> {
        self.sender.send(event).map_err(|_| HttpError::Cancelled)
    }

    fn finish_body(&mut self) {
        if let Some(body) = self.body.take() {
            body.state.lock().unwrap().done = true;
            body.ready.notify_one();
        }
    }
}

impl Drop for RunOutput {
    fn drop(&mut self) {
        self.finish_body();
    }
}

impl RunInput {
    pub(crate) async fn recv(&mut self) -> Result<Option<RunEvent>, HttpError> {
        loop {
            if let Some(body) = &self.body {
                match body.read().await {
                    Ok(Some(chunk)) => return Ok(Some(RunEvent::Exchange(Event::Body(chunk)))),
                    Ok(None) => self.body = None,
                    Err(error) => {
                        self.body = None;
                        self.receiver.close();
                        return Err(HttpError::EventBuffer(error.to_string()));
                    }
                }
            }
            match self.receiver.recv().await {
                Some(Queued::Event(event)) => return Ok(Some(event)),
                Some(Queued::Body(body)) => self.body = Some(body),
                None => return Ok(None),
            }
        }
    }
}

#[derive(Default)]
struct BodyPipe {
    state: Mutex<BodyState>,
    ready: Notify,
}

#[derive(Default)]
struct BodyState {
    memory: VecDeque<Bytes>,
    spill: Option<Spill>,
    done: bool,
}

// An unnamed scratch file preserves chunk boundaries when the reader falls
// behind. It is closed as soon as the reader catches up or drops the run.
struct Spill {
    file: File,
    read: u64,
    written: u64,
}

impl Spill {
    fn new() -> io::Result<Self> {
        Ok(Self {
            file: tempfile::tempfile()?,
            read: 0,
            written: 0,
        })
    }

    fn append(&mut self, chunk: &Bytes) -> Result<(), HttpError> {
        let len = u32::try_from(chunk.len()).map_err(|_| HttpError::EventBufferFull {
            max: SPILL_CAPACITY,
        })?;
        let end = self.written + 4 + u64::from(len);
        if end > SPILL_CAPACITY {
            return Err(HttpError::EventBufferFull {
                max: SPILL_CAPACITY,
            });
        }
        self.file
            .seek(SeekFrom::Start(self.written))
            .map_err(buffer_io)?;
        self.file.write_all(&len.to_le_bytes()).map_err(buffer_io)?;
        self.file.write_all(chunk).map_err(buffer_io)?;
        self.written = end;
        Ok(())
    }

    fn take(&mut self) -> io::Result<Bytes> {
        self.file.seek(SeekFrom::Start(self.read))?;
        let mut len = [0; 4];
        self.file.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len);
        let mut chunk = vec![0; len as usize];
        self.file.read_exact(&mut chunk)?;
        self.read += 4 + u64::from(len);
        Ok(chunk.into())
    }
}

impl BodyPipe {
    fn write(&self, chunk: Bytes) -> Result<(), HttpError> {
        let mut state = self.state.lock().unwrap();
        if let Some(spill) = &mut state.spill {
            spill.append(&chunk)?;
        } else if state.memory.len() < EVENT_CAPACITY {
            state.memory.push_back(chunk);
        } else {
            let mut spill = Spill::new().map_err(buffer_io)?;
            spill.append(&chunk)?;
            state.spill = Some(spill);
        }
        drop(state);
        self.ready.notify_one();
        Ok(())
    }

    async fn read(&self) -> io::Result<Option<Bytes>> {
        loop {
            {
                let mut state = self.state.lock().unwrap();
                if let Some(chunk) = state.memory.pop_front() {
                    return Ok(Some(chunk));
                }
                if let Some(spill) = &mut state.spill {
                    let chunk = spill.take()?;
                    if spill.read == spill.written {
                        state.spill = None;
                    }
                    return Ok(Some(chunk));
                }
                if state.done {
                    return Ok(None);
                }
            }
            self.ready.notified().await;
        }
    }
}

fn buffer_io(error: io::Error) -> HttpError {
    HttpError::EventBuffer(error.to_string())
}
