//! The inference library retains its tensor pool for the process lifetime.
//! Only the OCR thread owns a client. Dropping it releases the entire pool
//! without disturbing PDFium, the current selection or recognized text.
use super::{child_command, invalid, read_header, write_header};
use crate::{
    ocr::{Bitmap, Engine, Line, MODEL_DIR, Tier, cache},
    protocol::PdfError,
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ExitCode},
    sync::mpsc,
    thread,
    time::Duration,
};

const MODE: &str = "--pdf-reader-ocr";
const FAILED: &str = "pro.ocr.failed";
type Output = Result<Vec<Line>, PdfError>;

pub(crate) fn is_child() -> bool {
    std::env::args_os().skip(1).eq([MODE])
}

pub(crate) fn serve() -> ExitCode {
    let Some(dir) = std::env::var_os(MODEL_DIR)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return ExitCode::FAILURE;
    };
    // Keep the deadline inside the helper. Even if the renderer is killed
    // during a stuck inference, this process cannot linger indefinitely.
    let (progress, activity) = mpsc::channel();
    let worker = thread::spawn(move || {
        run(&dir, io::stdin().lock(), io::stdout(), move || {
            let _ = progress.send(());
        })
    });
    loop {
        match activity.recv_timeout(Duration::from_secs(120)) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => return ExitCode::FAILURE,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return match worker.join() {
                    Ok(Ok(())) => ExitCode::SUCCESS,
                    _ => ExitCode::FAILURE,
                };
            }
        }
    }
}

fn read_bitmap(input: &mut impl Read) -> io::Result<Bitmap> {
    let (width, height): (u32, u32) = read_header(input)?;
    // raster() targets 2000 pixels on the longer axis, plus crop rounding.
    if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
        return Err(invalid());
    }
    let mut bgra = vec![0; (width * height * 4) as usize];
    input.read_exact(&mut bgra)?;
    Ok(Bitmap {
        width,
        height,
        bgra,
    })
}

fn run(
    dir: &Path,
    mut input: impl Read,
    mut output: impl Write,
    progress: impl Fn(),
) -> io::Result<()> {
    let tier = read_header(&mut input)?;
    progress();
    let engine = Engine::open(dir, tier);
    write_header(&mut output, &engine.as_ref().map(|_| ()))?;
    output.flush()?;
    progress();
    if let Ok(engine) = engine {
        while let Ok(bitmap) = read_bitmap(&mut input) {
            progress();
            write_header(&mut output, &engine.recognize(bitmap))?;
            output.flush()?;
            progress();
        }
    }
    Ok(())
}

struct Client {
    input: Box<dyn Read>,
    output: Box<dyn Write>,
    child: Option<Child>,
}

impl Drop for Client {
    fn drop(&mut self) {
        // The client lives on the OCR thread, never on PDFium's request loop.
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Client {
    fn connect(dir: &Path) -> io::Result<Self> {
        // The Rust test executable has no app entry point. Exercise the same
        // framing and model loader over real pipes in the fixture tests.
        #[cfg(test)]
        if !super::is_child() {
            let (requests, output) = io::pipe()?;
            let (input, replies) = io::pipe()?;
            let dir = dir.to_owned();
            thread::spawn(move || {
                let _ = run(&dir, requests, replies, || {});
            });
            return Ok(Self {
                input: Box::new(input),
                output: Box::new(output),
                child: None,
            });
        }
        let mut child = child_command(MODE)?.env(MODEL_DIR, dir).spawn()?;
        let input = Box::new(child.stdout.take().unwrap());
        let output = Box::new(child.stdin.take().unwrap());
        Ok(Self {
            input,
            output,
            child: Some(child),
        })
    }

    fn open(dir: &Path, tier: Tier) -> Result<Self, PdfError> {
        let mut client = Self::connect(dir).map_err(|_| FAILED)?;
        write_header(&mut client.output, &tier).map_err(|_| FAILED)?;
        read_header::<Result<(), PdfError>>(&mut client.input).map_err(|_| FAILED)??;
        Ok(client)
    }

    fn begin(&mut self, bitmap: &Bitmap) -> io::Result<()> {
        write_header(&mut self.output, &(bitmap.width, bitmap.height))
    }
}

pub(crate) fn recognizer(
    dir: PathBuf,
    tier: Tier,
) -> Result<impl FnMut(Bitmap) -> Output, PdfError> {
    let mut client = Client::open(&dir, tier)?;
    Ok(move |bitmap| {
        // A helper may have exited between pages. Reconnect once only before
        // sending pixels. Never replay a page that crashed a running model.
        if client.begin(&bitmap).is_err() {
            client = Client::open(&dir, tier)?;
            client.begin(&bitmap).map_err(|_| FAILED)?;
        }
        client.output.write_all(&bitmap.bgra).map_err(|_| FAILED)?;
        drop(bitmap);
        let lines = read_header::<Output>(&mut client.input).map_err(|_| FAILED)??;
        if !cache::valid(&lines) {
            return Err(FAILED.into());
        }
        Ok(lines)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_or_truncated_crops_before_inference() {
        for size in [(0u32, 1u32), (2049, 1), (1, u32::MAX), (1, 2)] {
            let mut bytes = vec![];
            write_header(&mut bytes, &size).unwrap();
            bytes.extend([1, 2, 3, 4]);
            assert!(read_bitmap(&mut &bytes[..]).is_err());
        }
    }
}
