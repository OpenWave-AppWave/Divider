use super::*;
use crate::testkit::{Rng, State, Workload, assert_same, state, workload};

const COLS: u16 = 80;
const ROWS: u16 = 24;

fn fed(bytes: &[u8]) -> Terminal {
    let mut t = new_terminal(COLS, ROWS).unwrap();
    t.vt_write(bytes);
    t
}

fn restored(server: &Terminal) -> Terminal {
    fed(&vt_snapshot(server).unwrap())
}

fn check_cut(data: &[u8], cut: usize, reference: &State) {
    // The server is fed in arbitrary chunks, as a PTY delivers them.
    let mut server = new_terminal(COLS, ROWS).unwrap();
    for chunk in data[..cut].chunks(4093) {
        server.vt_write(chunk);
    }
    let mut client = restored(&server);
    assert_same(
        &state(&client),
        &state(&server),
        &format!("right after the snapshot at {cut}"),
    );
    client.vt_write(&data[cut..]);
    assert_same(
        &state(&client),
        reference,
        &format!("at the end, cut at {cut}"),
    );
}

#[test]
fn snapshot_of_blank_terminal_is_blank() {
    let server = fed(b"");
    assert_eq!(state(&restored(&server)), state(&server));
}

#[test]
fn snapshot_restores_alternate_screen_and_primary_history() {
    let mut data = Vec::new();
    for i in 0..100 {
        data.extend_from_slice(format!("\x1b[3{}mline {i}\x1b[0m\r\n", i % 8).as_bytes());
    }
    data.extend_from_slice(b"prompt$ ");
    data.extend_from_slice(b"\x1b[?1049h\x1b[2J\x1b[5;10H\x1b[1;35mfull screen\x1b[0m\x1b[?25l");
    let server = fed(&data);
    let mut client = restored(&server);
    assert_eq!(client.active_screen().unwrap(), Screen::Alternate);
    assert_eq!(state(&client), state(&server));
    // After the program exits, the shell screen and its history are back.
    let tail = b"\x1b[?25h\x1b[?1049lexit\r\nmore\r\n";
    let mut server = server;
    server.vt_write(tail);
    client.vt_write(tail);
    assert_eq!(client.active_screen().unwrap(), Screen::Primary);
    assert_eq!(state(&client), state(&server));
    assert!(client.scrollback_rows().unwrap() >= 70);
}

#[test]
fn snapshot_mid_escape_sequence_and_utf8() {
    let data = "abc\x1b[31;1mred\x1b]0;title\x07 日本語 \x1b[0m end\r\n".as_bytes();
    let reference = state(&fed(data));
    for cut in 0..=data.len() {
        check_cut(data, cut, &reference);
    }
}

#[test]
fn snapshot_keeps_ten_thousand_lines() {
    let data = workload(Workload::Log, 7, 12_000, COLS, ROWS);
    let server = fed(&data);
    let client = restored(&server);
    assert!(client.scrollback_rows().unwrap() >= SCROLLBACK_LINES);
    assert_eq!(state(&client), state(&server));
}

fn random_cuts(seed: u64, cuts: usize) {
    let mut rng = Rng::new(seed);
    for kind in Workload::ALL {
        let data = workload(kind, rng.next_u64(), 600, COLS, ROWS);
        let reference = state(&fed(&data));
        for _ in 0..cuts {
            let cut = rng.below(data.len() as u64 + 1) as usize;
            check_cut(&data, cut, &reference);
        }
    }
}

#[test]
fn snapshot_random_cuts_over_workloads() {
    random_cuts(42, 8);
}

/// SC-001 at the emulator level: 300 random cuts per workload shape.
#[test]
#[ignore = "long: run with --ignored"]
fn snapshot_random_cuts_long() {
    for seed in 0..10 {
        random_cuts(1000 + seed, 30);
    }
}
