//! One small, local JSON POST per connection. A slow client has at most
//! 750 ms and is never handled on the UI or recording thread.
use super::{Filters, Game, Moment, Status, events};
use crate::widgets::Context;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, RecvTimeoutError::Timeout, Sender, SyncSender},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_HEADER: usize = 4096;
const MAX_BODY: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_millis(750);

fn headers(bytes: &[u8]) -> Option<(usize, bool)> {
    let mut lines = std::str::from_utf8(bytes).ok()?.split("\r\n");
    if !matches!(
        lines.next()?,
        "POST /vectorpanel HTTP/1.0" | "POST /vectorpanel HTTP/1.1"
    ) {
        return None;
    }
    let mut length = None;
    let mut expect = false;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        let value = value.trim();
        if key.is_empty()
            || key.bytes().any(|b| !b.is_ascii_graphic())
            || key.eq_ignore_ascii_case("Transfer-Encoding")
            || key.eq_ignore_ascii_case("Content-Encoding")
        {
            return None;
        }
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            length = Some(value.parse::<usize>().ok()?);
        } else if key.eq_ignore_ascii_case("Expect") {
            if !value.eq_ignore_ascii_case("100-continue") {
                return None;
            }
            expect = true;
        }
    }
    Some((length.filter(|n| (1..=MAX_BODY).contains(n))?, expect))
}

fn read_body(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    let mut bytes = [0u8; MAX_HEADER];
    let mut used = 0;
    let (mut body, mut count) = loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut bytes[used..]).ok()?;
        if n == 0 {
            return None;
        }
        used += n;
        if let Some(end) = bytes[..used].windows(4).position(|s| s == b"\r\n\r\n") {
            let (length, expect) = headers(&bytes[..end])?;
            let prefix = &bytes[end + 4..used];
            if prefix.len() > length {
                return None;
            }
            if expect && prefix.is_empty() {
                stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
            }
            let mut body = vec![0; length];
            body[..prefix.len()].copy_from_slice(prefix);
            break (body, prefix.len());
        }
        if used == MAX_HEADER {
            return None;
        }
    };
    while count < body.len() {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream.set_read_timeout(Some(left)).ok()?;
        let n = stream.read(&mut body[count..]).ok()?;
        if n == 0 {
            return None;
        }
        count += n;
    }
    Some(body)
}

type Report = (Instant, Status, Option<Moment>);

fn handle(
    mut stream: TcpStream,
    game: Game,
    filters: Filters,
    tracker: &mut events::Tracker,
) -> Report {
    let at = Instant::now();
    if stream.set_nonblocking(false).is_err()
        || stream
            .set_write_timeout(Some(Duration::from_millis(150)))
            .is_err()
    {
        return (at, Status::Invalid, None);
    }
    let (status, moment) = match read_body(&mut stream) {
        Some(body) => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            tracker.receive(game, filters, &body, at, now)
        }
        None => (Status::Invalid, None),
    };
    let code = match status {
        Status::Rejected => "403 Forbidden",
        Status::Invalid => "400 Bad Request",
        _ => "200 OK",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    (at, status, moment)
}

pub(super) struct Monitor {
    _stop: Sender<()>,
    pub(super) reports: Receiver<Report>,
}

impl Monitor {
    #[cfg(all(test, not(feature = "ui-smoke-test")))]
    pub(super) fn fixture(socket: TcpListener, game: Game, filters: Filters) -> Self {
        let (shutdown, stop) = mpsc::channel();
        let (tx, reports) = mpsc::sync_channel(8);
        std::thread::spawn(move || serve(socket, game, filters, &stop, &tx, &Context::default()));
        Self {
            _stop: shutdown,
            reports,
        }
    }

    pub(super) fn start(ctx: Context, game: Game, filters: Filters) -> io::Result<Self> {
        let (shutdown, stop) = mpsc::channel();
        let (tx, reports) = mpsc::sync_channel(8);
        std::thread::Builder::new()
            .name(format!("highlights-{}", game.port()))
            .spawn(move || {
                // A previous reader may still be finishing its last request.
                let deadline = Instant::now() + Duration::from_secs(1);
                while stop.try_recv() == Err(mpsc::TryRecvError::Empty) {
                    match TcpListener::bind((Ipv4Addr::LOCALHOST, game.port())) {
                        Ok(socket) => {
                            serve(socket, game, filters, &stop, &tx, &ctx);
                            break;
                        }
                        Err(err)
                            if err.kind() == io::ErrorKind::AddrInUse
                                && Instant::now() < deadline =>
                        {
                            if stop.recv_timeout(Duration::from_millis(80)) != Err(Timeout) {
                                return;
                            }
                        }
                        Err(_) => {
                            let _ = tx.try_send((Instant::now(), Status::InUse, None));
                            break;
                        }
                    }
                }
                drop(tx);
                ctx.request_repaint();
            })?;
        Ok(Self {
            _stop: shutdown,
            reports,
        })
    }
}

fn serve(
    socket: TcpListener,
    game: Game,
    filters: Filters,
    stop: &Receiver<()>,
    tx: &SyncSender<Report>,
    ctx: &Context,
) {
    if socket.set_nonblocking(true).is_err() {
        return;
    }
    let mut tracker = events::Tracker::default();
    let mut last = Instant::now();
    let mut current = Status::Waiting;
    while stop.try_recv() == Err(mpsc::TryRecvError::Empty) {
        let report = match socket.accept() {
            Ok((stream, peer)) if peer.ip().is_loopback() => {
                last = Instant::now();
                handle(stream, game, filters, &mut tracker)
            }
            Ok(_) => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if stop.recv_timeout(Duration::from_millis(40)) != Err(Timeout) {
                    return;
                }
                if current == Status::Waiting || last.elapsed() <= events::GAP {
                    continue;
                }
                tracker = events::Tracker::default();
                (Instant::now(), Status::Waiting, None)
            }
            Err(_) => return,
        };
        if (current != report.1 || report.2.is_some()) && tx.try_send(report).is_ok() {
            current = report.1;
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_post_only_with_bounded_and_unambiguous_length() {
        let prefix = "POST /vectorpanel HTTP/1.1\r\n";
        assert_eq!(
            headers(format!("{prefix}content-length: 1024\r\nExpect: 100-continue").as_bytes()),
            Some((1024, true))
        );
        for invalid in [
            "Content-Length: 0",
            "Content-Length: 65537",
            "Content-Length: -1",
            "Content-Length: 1\r\nTransfer-Encoding: chunked",
            "Content-Length: 8\r\nContent-Length: 8",
            "Host: localhost",
            "Content-Length: 2\r\nContent-Encoding: gzip",
        ] {
            assert!(headers(format!("{prefix}{invalid}").as_bytes()).is_none());
        }
        assert!(headers(b"GET /vectorpanel HTTP/1.1\r\nContent-Length: 2").is_none());
        assert!(headers(b"POST / HTTP/1.1\r\nContent-Length: 2").is_none());
    }
}
