//! PresentMon stdout CSV and bounded stderr diagnostics. The CSV reader owns
//! its buffers for the entire stream. No per-frame String array or line copy.

use anyhow::{Context, Result, bail, ensure};
use csv::{ReaderBuilder, StringRecord};
use std::io::{self, BufRead, BufReader, Read};

/// Only explicit generated-frame labels from PresentMon 2.5.1's
/// CsvOutput.cpp::FrameTypeToString. "Application" also covers uninstrumented
/// and repeated frames, so it cannot establish that frame generation is off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Generation {
    IntelXeSS,
    AmdAfmf,
}

impl Generation {
    fn parse(field: &str) -> Option<Self> {
        match field {
            "Intel XeSS-FG" => Some(Self::IntelXeSS),
            "AMD AFMF" => Some(Self::AmdAfmf),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::IntelXeSS => "Intel XeSS-FG",
            Self::AmdAfmf => "AMD AFMF",
        }
    }
}

/// A borrowed row. A stream decoder can reuse its CSV buffer after record().
#[derive(Clone, Copy, Debug)]
pub struct Present<'a> {
    pub pid: u32,
    pub name: &'a str,
    pub swap_chain: &'a str,
    pub present_mode: &'a str,
    pub generation: Option<Generation>,
    pub timestamp_ms: f64,
    pub duration_ms: f64,
    pub render_ms: Option<f64>,
    pub display_ms: Option<f64>,
    pub dropped: Option<bool>,
}

fn placeholder(value: &str) -> bool {
    let value = value.trim().trim_matches(['<', '>', '(', ')', '[', ']']);
    matches!(value, "" | "-" | "?" | "0")
        || ["unknown", "n/a", "na", "null", "unavailable", "unnamed"]
            .iter()
            .any(|missing| value.eq_ignore_ascii_case(missing))
}

impl Present<'_> {
    /// Validate *before* any process lookup, lifetime change or freshness update.
    pub fn is_valid(&self) -> bool {
        let name = self
            .name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .trim();
        let chain = self.swap_chain.trim();
        let address = chain
            .strip_prefix("0x")
            .or_else(|| chain.strip_prefix("0X"))
            .unwrap_or(chain);
        self.pid != 0
            && self.timestamp_ms.is_finite()
            && (0.0..=u64::MAX as f64).contains(&self.timestamp_ms)
            && self.duration_ms > 0.0
            && (1000.0 / self.duration_ms).is_finite()
            && self.duration_ms <= u64::MAX as f64
            // "N/A" contains a path separator. Reject placeholders before
            // reducing a Windows path to its executable name.
            && (self.name.len() == name.len() || !placeholder(self.name))
            && !placeholder(name)
            && !placeholder(chain)
            && self.name.len() <= 32_768
            && name.len() <= 1_024
            && self.swap_chain.len() <= 256
            && self.present_mode.len() <= 1_024
            && !address.bytes().all(|b| b == b'0')
            && !self.name.contains(char::is_control)
            && !self.swap_chain.contains(char::is_control)
            && !self.present_mode.contains(char::is_control)
    }
}

const MAX_RECORD_BYTES: usize = 64 * 1024;

// Limit how much input the CSV decoder can pull for one record. A broken
// opening quote must not make it collect the rest of an hours-long session.
struct Limited<R> {
    input: R,
    remaining: usize,
}

impl<R: Read> Read for Limited<R> {
    fn read(&mut self, dest: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized PresentMon record",
            ));
        }
        let len = dest.len().min(self.remaining);
        let n = self.input.read(&mut dest[..len])?;
        self.remaining -= n;
        Ok(n)
    }
}

#[derive(Debug)]
pub(super) enum Event<'a> {
    Header,
    Rejected,
    Frame(Present<'a>),
}

struct Columns {
    width: usize,
    application: usize,
    pid: usize,
    chain: usize,
    time: usize,
    to_ms: f64,
    interval: usize,
    render: Option<usize>,
    display: Option<usize>,
    dropped: Option<usize>,
    mode: Option<usize>,
    frame_type: Option<usize>,
}

impl Columns {
    fn parse(header: &StringRecord) -> Result<Self> {
        let find = |name: &str| -> Result<Option<usize>> {
            let mut matches = header.iter().enumerate().filter(|(_, field)| {
                field
                    .trim()
                    .trim_start_matches('\u{feff}')
                    .trim()
                    .eq_ignore_ascii_case(name)
            });
            let first = matches.next().map(|(index, _)| index);
            ensure!(matches.next().is_none(), "duplicate {name} column");
            Ok(first)
        };
        let require = |name: &str| -> Result<usize> {
            find(name)?.with_context(|| format!("missing {name} column"))
        };
        let (time, to_ms) = match (find("TimeInMs")?, find("TimeInSeconds")?) {
            (Some(ms), None) => (ms, 1.0),
            (None, Some(seconds)) => (seconds, 1000.0),
            _ => bail!("expected one timestamp column (TimeInMs or TimeInSeconds)"),
        };
        Ok(Self {
            width: header.len(),
            application: require("Application")?,
            pid: require("ProcessID")?,
            chain: require("SwapChainAddress")?,
            time,
            to_ms,
            interval: require("MsBetweenPresents")?,
            render: find("MsUntilRenderComplete")?.or(find("MsRenderPresentLatency")?),
            display: find("MsUntilDisplayed")?,
            dropped: find("Dropped")?,
            mode: find("PresentMode")?,
            frame_type: find("FrameType")?,
        })
    }

    fn frame<'a>(&self, record: &'a StringRecord, name_buf: &'a mut String) -> Option<Present<'a>> {
        let extra = record.len().checked_sub(self.width)?;
        let name = if extra == 0 {
            record.get(self.application)?.trim()
        } else {
            // Some CSV producers print a bare executable path containing a
            // comma. Repair only an unambiguous leading Application field.
            // Normally the CSV decoder has already handled a quoted path.
            if self.application != 0
                || self.pid != 1
                || !record
                    .get(extra)?
                    .trim_end()
                    .as_bytes()
                    .last_chunk::<4>()?
                    .eq_ignore_ascii_case(b".exe")
            {
                return None;
            }
            name_buf.clear();
            for (i, part) in record.iter().take(extra + 1).enumerate() {
                if i > 0 {
                    name_buf.push(',');
                }
                name_buf.push_str(part);
            }
            name_buf.trim()
        };
        let field = |index: usize| record.get(index + extra).map(str::trim);
        let pid = field(self.pid)?;
        if !pid.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let timing = |column: Option<usize>| {
            column
                .and_then(field)?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.)
        };
        let dropped = match self.dropped.and_then(field) {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        let row = Present {
            name,
            pid: pid.parse().ok()?,
            swap_chain: field(self.chain)?,
            timestamp_ms: field(self.time)?.parse::<f64>().ok()? * self.to_ms,
            duration_ms: field(self.interval)?.parse().ok()?,
            render_ms: timing(self.render),
            display_ms: timing(self.display).filter(|_| dropped != Some(true)),
            dropped,
            present_mode: self.mode.and_then(field).unwrap_or_default(),
            generation: self
                .frame_type
                .and_then(field)
                .and_then(Generation::parse)
                .filter(|_| dropped != Some(true)),
        };
        row.is_valid().then_some(row)
    }
}

pub(super) fn read(mut input: impl Read, mut visit: impl FnMut(Event<'_>) -> bool) -> Result<()> {
    // A pipe read can contain exactly the three BOM bytes. Handle it before
    // csv-core, which otherwise treats that empty first chunk as EOF.
    let mut prefix = [0; 3];
    input
        .read_exact(&mut prefix)
        .context("Reading PresentMon CSV header")?;
    let prefix = if prefix == *b"\xef\xbb\xbf" {
        &[][..]
    } else {
        &prefix[..]
    };
    let mut csv = ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(Limited {
            input: prefix.chain(input),
            remaining: MAX_RECORD_BYTES,
        });
    let mut record = StringRecord::new();
    let mut name_buf = String::new();
    let mut columns: Option<Columns> = None;
    let mut preamble = 0;
    loop {
        csv.get_mut().remaining = MAX_RECORD_BYTES;
        let event = match csv.read_record(&mut record) {
            Ok(false) => {
                ensure!(columns.is_some(), "PresentMon ended without a CSV header");
                return Ok(());
            }
            Err(error) if matches!(error.kind(), csv::ErrorKind::Utf8 { .. }) => Event::Rejected,
            Err(error) => return Err(error).context("Reading PresentMon CSV"),
            Ok(true) if columns.is_none() && record.len() == 1 && preamble < 8 => {
                preamble += 1;
                continue;
            }
            Ok(true) => {
                if let Some(row) = columns
                    .as_ref()
                    .and_then(|s| s.frame(&record, &mut name_buf))
                {
                    Event::Frame(row)
                } else if columns.is_none()
                    || (record
                        .iter()
                        .any(|v| v.trim().eq_ignore_ascii_case("ProcessID"))
                        && record
                            .iter()
                            .any(|v| v.trim().eq_ignore_ascii_case("Application")))
                {
                    // A repeated header can change the entire order or time unit.
                    // Resolve it independently, only after rejecting the row as data.
                    columns =
                        Some(Columns::parse(&record).context("Unsupported PresentMon CSV header")?);
                    Event::Header
                } else {
                    Event::Rejected
                }
            }
        };
        if !visit(event) {
            return Ok(());
        }
    }
}

pub(super) fn read_errors(input: impl Read) -> io::Result<Option<String>> {
    let mut message = None;
    let mut lines = BufReader::new(input);
    let mut line = Vec::new();
    loop {
        line.clear();
        if lines.by_ref().take(2048).read_until(b'\n', &mut line)? == 0 {
            return Ok(message);
        }
        if !line.ends_with(b"\n") {
            lines.skip_until(b'\n')?;
        }
        let decoded = String::from_utf8_lossy(&line);
        let text = decoded.trim();
        if !text.is_empty() {
            let lower = text.to_ascii_lowercase();
            let denied = ["access denied", "access is denied", "permission denied"]
                .iter()
                .any(|s| lower.contains(s));
            if denied {
                message = Some("Windows denied access to PresentMon tracing. Check Performance Log Users permissions.".into());
            } else if message.is_none() || lower.starts_with("error:") {
                message = Some(text.to_owned());
            }
        }
    }
}
