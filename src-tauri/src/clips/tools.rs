//! Roda ffmpeg, ffprobe e yt-dlp para os clipes: cancelar encerra o programa e os filhos dele.

use crate::convert::find_tool;
use crate::drive::Error;
use std::collections::HashSet;
use std::io::Read;
use std::process::{ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

static RUNNING: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

/// Ao sair do app, nada que os clipes abriram continua rodando.
pub fn kill_all() {
    for pid in RUNNING.lock().unwrap().take().into_iter().flatten() {
        crate::platform::kill_tree(pid);
    }
}

pub fn tool(name: &str) -> Result<Command, Error> {
    let missing = if name == "yt-dlp" { crate::youtube::MISSING } else { crate::convert::FFMPEG_MISSING };
    let mut command = Command::new(find_tool(name).ok_or_else(|| Error::Message(missing.into()))?);
    crate::platform::quiet(&mut command);
    crate::platform::own_group(&mut command);
    command.env("PYTHONUTF8", "1");
    Ok(command)
}

/// Roda ate o fim, entregando a saida a `read`. Devolve o que `read` leu e o texto de erro do programa.
pub fn run<T>(command: &mut Command, cancel: &AtomicBool, read: impl FnOnce(ChildStdout) -> T) -> Result<(T, String), Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Message(crate::i18n::code("err.ffmpegStart", &[&e.to_string()])))?;
    let pid = child.id();
    RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).insert(pid);
    let (stdout, mut stderr) = (child.stdout.take().expect("stdout"), child.stderr.take().expect("stderr"));
    let finished = Arc::new(AtomicBool::new(false));
    let (value, text) = std::thread::scope(|scope| {
        let errors = scope.spawn(move || {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        });
        let done = finished.clone();
        scope.spawn(move || {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    crate::platform::kill_tree(pid);
                    return;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
        });
        let value = read(stdout);
        let text = errors.join().unwrap_or_default();
        finished.store(true, Ordering::Relaxed);
        (value, text)
    });
    let status = child.wait();
    if let Some(running) = RUNNING.lock().unwrap().as_mut() {
        running.remove(&pid);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if status.is_ok_and(|s| s.success()) {
        Ok((value, text))
    } else {
        Err(Error::Message(text))
    }
}

pub fn read_all(mut out: ChildStdout) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = out.read_to_end(&mut bytes);
    bytes
}

/// Fim da mensagem do ffmpeg, que costuma dizer o motivo.
pub fn tail(error: Error) -> Error {
    match error {
        Error::Message(text) if text.starts_with("err.") => Error::Message(text),
        Error::Message(text) => {
            let line = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("err.ffmpegFailed");
            Error::Message(line.trim().chars().take(240).collect())
        }
        other => other,
    }
}
