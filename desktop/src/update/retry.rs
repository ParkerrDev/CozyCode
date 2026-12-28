//! A failed initial read has no Worker. Retry it independently and attach a
//! worker only once the workspace and its initial snapshot are both readable.
use super::Studio;
use crate::{Data, Store};
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Snapshot = Result<(Store, Box<Data>), String>;

pub(crate) struct Retry(Receiver<Snapshot>);

impl Studio {
    pub(crate) fn retry_open(
        &mut self,
        open: impl FnOnce() -> omarchycode::Result<Store> + Send + 'static,
    ) {
        if self.store.is_some() || self.retry.is_some() || self.pending.quit {
            return;
        }
        let Some(wake) = self.speech.wake.clone() else {
            return;
        };
        let (send, receive) = mpsc::channel();
        match std::thread::Builder::new()
            .name("reopen".into())
            .spawn(move || {
                let snapshot = open().and_then(|store| {
                    let data = Data::read(&store, &[])?;
                    Ok((store, Box::new(data)))
                });
                if send.send(snapshot.map_err(|e| e.to_string())).is_ok() {
                    wake();
                }
            }) {
            Ok(_) => self.retry = Some(Retry(receive)),
            Err(error) => self.note = Some(error.to_string()),
        }
    }

    pub(crate) fn poll_reopen(&mut self) -> bool {
        let Some(retry) = &self.retry else {
            return false;
        };
        let result = match retry.0.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Err("Could not read the workspace. Try again.".into())
            }
            Ok(reply) => reply,
        };
        self.retry = None;
        match result {
            Err(error) => self.note = Some(error),
            Ok((store, data)) => {
                let Some(wake) = self.speech.wake.clone() else {
                    return false;
                };
                let mut app = Self::new_workspace(Some(store), *data, None);
                app.restore(std::env::var("OMARCHYCODE_DRAFT").unwrap_or_default());
                app.load_options();
                app.load_computers();
                if self.library_ui.interactive {
                    app = app.launch_workspace(None);
                }
                *self = app;
                self.setup(wake);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{pump_until, workspace};
    use anyhow::Result;

    #[test]
    fn a_failed_open_can_retry_without_losing_the_saved_window() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        crate::check::click(&mut rt, "pane-1/prompt")?;
        rt.paste("keep this draft");
        rt.frame(0.);
        assert_eq!(rt.state.active.draft.text, "keep this draft");
        rt.state.save_workspace()?;
        rt.update(|s, tx| {
            *s = Studio::open(Err(omarchycode::Error::Incompatible), String::new());
            s.setup(std::sync::Arc::new(|| {}));
            tx.settle();
        });
        rt.frame(0.);
        assert!(rt.find("retry-workspace").is_some());
        let path = dir.path().to_owned();
        rt.update(|s, _| s.retry_open(move || Store::at(path)));
        pump_until(&mut rt, |s| s.worker.is_some())?;
        assert_eq!(rt.state.active.draft.text, "keep this draft");
        assert!(rt.find("retry-workspace").is_none());
        Ok(())
    }
}
