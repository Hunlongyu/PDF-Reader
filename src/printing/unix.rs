//! CUPS receives only the selected, rendered pages. Finish the anonymous spool
//! file before starting lp so a cancelled or failed render never prints a prefix.
use super::{CANCELLED, FAILED, Job, Source};
use flate2::{Compression, write::ZlibEncoder};
use std::{
    io::{self, Seek, Write},
    process::Command,
};

const LP: &str = "/usr/bin/lp";

fn failed(_: io::Error) -> &'static str {
    FAILED
}

pub(super) fn run(job: &Job, pages: &Source) -> Result<(), &'static str> {
    if pages.cancelled() {
        return Err(CANCELLED);
    }
    if job.pages.is_empty() || job.copies == 0 {
        return Err(FAILED);
    }
    if !std::path::Path::new(LP).is_file() {
        return Err("print.no_printer");
    }
    let count = job.pages.len();
    let mut pdf = Pdf::new(tempfile::tempfile().map_err(failed)?, count).map_err(failed)?;
    for (done, &page) in job.pages.iter().enumerate() {
        // Source checks for cancellation before each size and band request.
        let sheet = Sheet::new(pages.size(page)?, job.auto_rotate, pages.max_dpi())?;
        pdf.page(sheet, job.grayscale, |region| {
            pages.raster(page, sheet.pixels, region, sheet.rotation)
        })?;
        pages.progress(done + 1, count);
    }
    let file = pdf.finish().map_err(failed)?;
    if pages.cancelled() {
        return Err(CANCELLED);
    }
    // From here the complete job belongs to CUPS. Never retry on an ambiguous
    // submission error, which could print a second copy.
    let result = command(job).stdin(file).output().map_err(failed)?;
    if result.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&result.stderr).to_ascii_lowercase();
    if error.contains("no default")
        || error.contains("scheduler not responding")
        || error.contains("printer or class does not exist")
    {
        Err("print.no_printer")
    } else {
        Err(FAILED)
    }
}

fn command(job: &Job) -> Command {
    let mut lp = Command::new(LP);
    let title = job.title.rsplit(['/', '\\']).next().unwrap_or_default();
    lp.env("LC_ALL", "C")
        .args([
            "-s",
            "-t",
            &title.replace(char::is_control, " "),
            "-n",
            &job.copies.to_string(),
        ])
        .args([
            "-o",
            "document-format=application/pdf",
            "-o",
            "Collate=true",
        ])
        // Rotation is baked into each raster, including mixed-orientation jobs.
        .args(["-o", "nopdfAutorotate"])
        .args(if job.fit {
            ["-o", "print-scaling=fit", "-o", "fit-to-page=true"]
        } else {
            ["-o", "print-scaling=none", "-o", "fit-to-page=false"]
        });
    if job.grayscale {
        lp.args(["-o", "print-color-mode=monochrome"]);
    }
    lp.arg("-");
    lp
}

#[derive(Clone, Copy)]
struct Sheet {
    points: (f32, f32),
    pixels: (u32, u32),
    rotation: u8,
}

impl Sheet {
    fn new((w, h): (f32, f32), auto: bool, dpi: u32) -> Result<Self, &'static str> {
        if ![w, h].iter().all(|v| v.is_finite() && *v > 0.) || dpi == 0 {
            return Err(FAILED);
        }
        let rotate = auto && w > h;
        let (w, h) = if rotate { (h, w) } else { (w, h) };
        // Limit oversized engineering drawings without changing physical size.
        let scale = (dpi.min(300) as f32 / 72.).min(8192. / w.max(h));
        let pixels = |n: f32| (n * scale).round().max(1.) as u32;
        Ok(Self {
            points: (w, h),
            pixels: (pixels(w), pixels(h)),
            rotation: u8::from(rotate),
        })
    }
}

// Compact opaque top-down PDFium BGRA in place. The source has already
// converted grayscale samples, so only one channel per pixel is needed.
fn pack(data: &mut [u8], gray: bool) -> &[u8] {
    let pixels = data.len() / 4;
    for i in 0..pixels {
        if gray {
            data[i] = data[i * 4];
        } else {
            let [b, g, r] = [data[i * 4], data[i * 4 + 1], data[i * 4 + 2]];
            data[i * 3..i * 3 + 3].copy_from_slice(&[r, g, b]);
        }
    }
    &data[..pixels * if gray { 1 } else { 3 }]
}

// One image stream per page avoids seams between bands. Its indirect length
// is written after compression, so we never buffer a whole page or document.
struct Pdf<W> {
    out: W,
    offsets: Vec<u64>,
}

impl<W: Write + Seek> Pdf<W> {
    fn object(&mut self) -> io::Result<()> {
        self.offsets.push(self.out.stream_position()?);
        writeln!(self.out, "{} 0 obj", self.offsets.len())
    }

    fn new(mut out: W, count: usize) -> io::Result<Self> {
        out.write_all(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
        let mut pdf = Self {
            out,
            offsets: Vec::new(),
        };
        pdf.object()?;
        writeln!(pdf.out, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
        pdf.object()?;
        write!(pdf.out, "<< /Type /Pages /Count {count} /Kids [")?;
        for i in 0..count {
            write!(pdf.out, "{} 0 R ", 3 + i * 4)?;
        }
        writeln!(pdf.out, "] >>\nendobj")?;
        Ok(pdf)
    }

    fn header(&mut self, sheet: Sheet, gray: bool) -> io::Result<u64> {
        let (w, h) = sheet.points;
        let (x, y) = sheet.pixels;
        let color = if gray { "DeviceGray" } else { "DeviceRGB" };
        self.object()?;
        let page = self.offsets.len();
        writeln!(
            self.out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] \
            /Resources << /XObject << /Im {} 0 R >> >> /Contents {} 0 R >>\nendobj",
            page + 2,
            page + 1
        )?;
        self.object()?;
        let ops = format!("q {w} 0 0 {h} 0 0 cm /Im Do Q");
        writeln!(
            self.out,
            "<< /Length {} >>\nstream\n{ops}\nendstream\nendobj",
            ops.len()
        )?;
        self.object()?;
        writeln!(
            self.out,
            "<< /Type /XObject /Subtype /Image /Width {x} /Height {y} \
            /ColorSpace /{color} /BitsPerComponent 8 /Filter /FlateDecode /Length {} 0 R >>\nstream",
            page + 3
        )?;
        self.out.stream_position()
    }

    fn page(
        &mut self,
        sheet: Sheet,
        gray: bool,
        mut raster: impl FnMut((u32, u32, u32, u32)) -> Result<Vec<u8>, &'static str>,
    ) -> Result<(), &'static str> {
        let start = self.header(sheet, gray).map_err(failed)?;
        let mut encoder = ZlibEncoder::new(&mut self.out, Compression::fast());
        let (w, h) = sheet.pixels;
        let mut y = 0;
        while y < h {
            let rows = (h - y).min(4_000_000 / w);
            let mut data = raster((0, y, w, rows))?;
            if data.len() != (w * rows * 4) as usize {
                return Err(FAILED);
            }
            encoder.write_all(pack(&mut data, gray)).map_err(failed)?;
            y += rows;
        }
        let end = encoder
            .finish()
            .map_err(failed)?
            .stream_position()
            .map_err(failed)?;
        writeln!(self.out, "\nendstream\nendobj").map_err(failed)?;
        self.object().map_err(failed)?;
        writeln!(self.out, "{}\nendobj", end - start).map_err(failed)
    }

    fn finish(mut self) -> io::Result<W> {
        let xref = self.out.stream_position()?;
        if xref > 9_999_999_999 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let size = self.offsets.len() + 1;
        writeln!(self.out, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in self.offsets {
            writeln!(self.out, "{offset:010} 00000 n ")?;
        }
        writeln!(
            self.out,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )?;
        self.out.rewind()?;
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    #[test]
    fn cups_accepts_only_stdin_and_keeps_the_title_one_argument() {
        let mut job = Job {
            title: "/private/-d other; $name\n.pdf".into(),
            owner: 0,
            pages: vec![2, 0],
            copies: 3,
            fit: true,
            auto_rotate: false,
            grayscale: true,
        };
        let lp = command(&job);
        let args: Vec<_> = lp.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert_eq!(&args[..5], &["-s", "-t", "-d other; $name .pdf", "-n", "3"]);
        assert_eq!(args.last(), Some(&"-"));
        assert!(args.contains(&"print-scaling=fit"));
        assert!(args.contains(&"print-color-mode=monochrome"));
        job.fit = false;
        assert!(command(&job).get_args().any(|a| a == "print-scaling=none"));
    }

    #[test]
    fn rotation_keeps_physical_size_and_respects_print_permission() {
        let normal = Sheet::new((720., 360.), false, 300).unwrap();
        assert_eq!((normal.pixels, normal.rotation), ((3000, 1500), 0));
        let rotated = Sheet::new((720., 360.), true, 150).unwrap();
        assert_eq!(rotated.points, (360., 720.));
        assert_eq!((rotated.pixels, rotated.rotation), ((750, 1500), 1));
        assert!(Sheet::new((f32::NAN, 20.), false, 300).is_err());
    }

    #[test]
    fn pdf_offsets_stream_lengths_and_pixels_match_in_page_order() {
        let mut pdf = Pdf::new(Cursor::new(Vec::new()), 2).unwrap();
        let sheet = Sheet::new((2., 1.), false, 72).unwrap();
        for gray in [false, true] {
            pdf.page(sheet, gray, |region| {
                assert_eq!(region, (0, 0, 2, 1));
                Ok(vec![1, 2, 3, 255, 4, 5, 6, 255])
            })
            .unwrap();
        }
        let file = pdf.finish().unwrap();
        assert_eq!(file.position(), 0);
        let bytes = file.into_inner();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Count 2 /Kids [3 0 R 7 0 R "));
        let xref: usize = text.lines().rev().nth(1).unwrap().parse().unwrap();
        let table = std::str::from_utf8(&bytes[xref..]).unwrap();
        assert!(table.starts_with("xref\n0 11\n"));
        let objects: Vec<_> = table
            .lines()
            .skip(3)
            .take(10)
            .enumerate()
            .map(|(i, line)| {
                let pos: usize = line[..10].parse().unwrap();
                let header = format!("{} 0 obj\n", i + 1);
                bytes[pos..].strip_prefix(header.as_bytes()).unwrap()
            })
            .collect();
        for (i, color, pixels) in [
            (4, "DeviceRGB", vec![3, 2, 1, 6, 5, 4]),
            (8, "DeviceGray", vec![1, 4]),
        ] {
            let image = objects[i];
            let header = String::from_utf8_lossy(image)
                .lines()
                .next()
                .unwrap()
                .to_owned();
            assert!(header.contains(color));
            let len: usize = String::from_utf8_lossy(objects[i + 1])
                .lines()
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let start = header.len() + "\nstream\n".len();
            assert!(image[start + len..].starts_with(b"\nendstream\n"));
            let mut decoded = Vec::new();
            flate2::read::ZlibDecoder::new(&image[start..start + len])
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, pixels);
        }
    }

    #[test]
    fn bands_are_bounded_and_interruption_is_propagated() {
        let mut pdf = Pdf::new(Cursor::new(Vec::new()), 1).unwrap();
        let sheet = Sheet::new((4000., 3000.), false, 72).unwrap();
        let result = pdf.page(sheet, false, |region| {
            assert_eq!(region, (0, 0, 4000, 1000));
            Err("print.cancelled")
        });
        assert_eq!(result, Err("print.cancelled"));
    }
}
