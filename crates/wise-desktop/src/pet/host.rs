//! Wise's side: starts and stops the pet process and tells it what to act out.
use super::State;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

/// What the user asked for by clicking the pet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// Show Wise as it is.
    Open,
    /// Show Wise at the runs.
    Runs,
    /// Show Wise at the inbox.
    Inbox,
    /// Put the pet away.
    Hide,
}

const WORDS: [(&str, Reply); 4] = [
    ("open", Reply::Open),
    ("runs", Reply::Runs),
    ("inbox", Reply::Inbox),
    ("hide", Reply::Hide),
];

impl Reply {
    pub(super) fn word(self) -> &'static str {
        WORDS.iter().find(|(_, r)| *r == self).map_or("", |w| w.0)
    }
}

/// A pet that keeps dying is left alone after this many tries.
const TRIES: u8 = 3;

#[derive(Default)]
pub struct Host {
    running: Option<(Child, ChildStdin)>,
    sent: String,
    /// 1 + the index into `WORDS`; 0 is none.
    reply: Arc<AtomicU8>,
    failures: u8,
    /// Why there is no pet although it is switched on.
    pub error: String,
}

impl Host {
    /// Brings the pet in line with `state`: started, told about a change, or (`None`) sent away.
    pub fn sync(&mut self, root: &Path, state: Option<&State>) {
        let Some(state) = state else {
            self.stop();
            self.failures = 0;
            self.error.clear();
            return;
        };
        if let Some((child, _)) = &mut self.running
            && let Ok(Some(status)) = child.try_wait()
        {
            self.running = None;
            self.fail(format!("it stopped ({status})"));
        }
        if self.running.is_none() {
            if self.failures >= TRIES {
                return;
            }
            match self.start(root) {
                Ok(started) => {
                    self.running = Some(started);
                    self.sent.clear();
                }
                Err(e) => return self.fail(e.to_string()),
            }
        }
        let line = state.to_line();
        if line != self.sent
            && let Some((_, input)) = &mut self.running
            && writeln!(input, "{line}")
                .and_then(|()| input.flush())
                .is_ok()
        {
            self.sent = line;
        }
    }

    pub fn take_reply(&mut self) -> Option<Reply> {
        let index = self.reply.swap(0, Ordering::SeqCst).checked_sub(1)?;
        WORDS.get(index as usize).map(|w| w.1)
    }

    /// Closes the pet; the next `sync` starts a new one.
    pub fn stop(&mut self) {
        if let Some((mut child, input)) = self.running.take() {
            // End of input is the pet's signal to leave; make sure of it, and collect the process.
            drop(input);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(700));
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }

    fn fail(&mut self, why: String) {
        self.failures += 1;
        if self.failures >= TRIES {
            self.error = format!("The pet could not stay on this desktop: {why}");
        }
    }

    fn start(&self, root: &Path) -> std::io::Result<(Child, ChildStdin)> {
        // The running program itself, even when its file was replaced by an update.
        #[cfg(target_os = "linux")]
        let program = std::path::PathBuf::from("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let program = std::env::current_exe()?;
        let mut command = Command::new(program);
        command
            .arg("--pet")
            .arg(super::place_file(root))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // A window this small needs no GPU, and a second GPU context costs far more memory.
            .env("ICED_BACKEND", "tiny-skia");
        if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_some() {
            command
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET");
        }
        let mut child = command.spawn()?;
        let missing = || std::io::Error::other("no pipe to the pet");
        let input = child.stdin.take().ok_or_else(missing)?;
        let output = child.stdout.take().ok_or_else(missing)?;
        let reply = self.reply.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Some(index) = WORDS.iter().position(|w| w.0 == line.trim()) {
                    reply.store(index as u8 + 1, Ordering::SeqCst);
                }
            }
        });
        Ok((child, input))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_read_once() {
        let mut host = Host::default();
        assert_eq!(host.take_reply(), None);
        host.reply.store(3, Ordering::SeqCst);
        assert_eq!(host.take_reply(), Some(Reply::Inbox));
        assert_eq!(host.take_reply(), None);
        assert!(WORDS.iter().all(|(word, reply)| reply.word() == *word));
    }

    #[test]
    fn a_pet_that_keeps_dying_is_given_up_with_a_reason_until_it_is_switched_off() {
        let mut host = Host::default();
        for _ in 0..TRIES {
            host.fail("no display".into());
        }
        assert!(host.error.contains("no display"));
        host.sync(Path::new("/tmp"), Some(&State::default()));
        assert!(host.running.is_none(), "no further tries");
        host.sync(Path::new("/tmp"), None);
        assert_eq!((host.failures, host.error.as_str()), (0, ""));
    }
}
