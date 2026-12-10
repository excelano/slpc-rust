//! A damaged container is given a verdict, never an I/O error.
//!
//! Each case is the shape of a disagreement differential fuzzing against
//! slpc-dart found: damage to the directory is non-conformance (SPEC 2.1), and
//! damage to the flyleaf member's own bytes leaves it unreadable (SPEC 2.2).

// Author: David M. Anderson
// Built with AI assistance (Claude, Anthropic)

mod support;

use std::io::Cursor;

use support::{container, flyleaf, raw_zip, Member};

use slpc::{validate, Malformed, Verdict, FLYLEAF_MEMBER};

fn verdict(bytes: &[u8]) -> Verdict {
    validate(Cursor::new(bytes)).expect("a verdict, not an error")
}

fn eocd(bytes: &[u8]) -> usize {
    bytes.len() - 22
}

fn put_u16(bytes: &mut [u8], at: usize, v: u16) {
    bytes[at..at + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], at: usize, v: u32) {
    bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn rejected_because(bytes: &[u8], why: &str) {
    match verdict(bytes) {
        Verdict::NonConformant(Malformed::NotAnArchive(m)) => assert!(m.contains(why), "{m}"),
        other => panic!("expected non-conformant for `{why}`, got {other:?}"),
    }
}

fn undetermined(bytes: &[u8]) {
    let v = verdict(bytes);
    assert!(matches!(v, Verdict::Undetermined(_)), "{v:?}");
}

#[test]
fn a_directory_size_that_overruns_the_end_record_is_not_a_container() {
    let mut bytes = container("report.pdf", b"pdf");
    let at = eocd(&bytes);
    put_u32(&mut bytes, at + 12, 11_640);
    rejected_because(&bytes, "does not lie where");
}

#[test]
fn a_directory_size_that_stops_short_of_the_end_record_is_not_a_container() {
    let mut bytes = container("report.pdf", b"pdf");
    let at = eocd(&bytes);
    let size = u32::from_le_bytes(bytes[at + 12..at + 16].try_into().unwrap());
    put_u32(&mut bytes, at + 12, size - 1);
    rejected_because(&bytes, "does not lie where");
}

#[test]
fn a_directory_offset_past_the_end_of_the_file_is_not_a_container() {
    let mut bytes = container("report.pdf", b"pdf");
    let at = eocd(&bytes);
    put_u32(&mut bytes, at + 16, 0x00FF_FFF0);
    rejected_because(&bytes, "does not lie where");
}

#[test]
fn a_directory_holding_more_records_than_it_counts_is_not_a_container() {
    let mut bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()),
        Member::new("a.txt", b"x"),
        Member::new("extra.txt", b"y"),
    ]);
    let at = eocd(&bytes);
    put_u16(&mut bytes, at + 8, 2);
    put_u16(&mut bytes, at + 10, 2);
    rejected_because(&bytes, "more than its record counts");
}

#[test]
fn a_zip64_locator_pointing_at_nothing_is_not_a_container() {
    for target in [0x7FFF_FFFFu64, 0x8000_0000_0000_0142] {
        let bytes = with_zip64_locator(target);
        rejected_because(&bytes, "Zip64");
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, &bytes).unwrap();
        match validate(file).expect("a verdict, not an error") {
            Verdict::NonConformant(Malformed::NotAnArchive(m)) => {
                assert!(m.contains("Zip64"), "{m}")
            }
            other => panic!("{other:?}"),
        }
    }
}

fn with_zip64_locator(target: u64) -> Vec<u8> {
    let bytes = container("report.pdf", b"pdf");
    let at = eocd(&bytes);
    let mut locator = Vec::new();
    locator.extend_from_slice(&0x0706_4B50u32.to_le_bytes());
    locator.extend_from_slice(&0u32.to_le_bytes());
    locator.extend_from_slice(&target.to_le_bytes());
    locator.extend_from_slice(&1u32.to_le_bytes());
    let mut damaged = bytes[..at].to_vec();
    damaged.extend_from_slice(&locator);
    damaged.extend_from_slice(&bytes[at..]);
    let directory_offset = u32::from_le_bytes(bytes[at + 16..at + 20].try_into().unwrap());
    let directory_size = u32::try_from(at).unwrap() + 20 - directory_offset;
    let moved = damaged.len() - 22;
    put_u32(&mut damaged, moved + 12, directory_size);
    damaged
}

#[test]
fn a_flyleaf_whose_bytes_fail_their_crc_is_undetermined() {
    let mut bytes = container("report.pdf", b"pdf");
    let text = flyleaf("report.pdf");
    let at = bytes
        .windows(text.len())
        .position(|w| w == text.as_bytes())
        .unwrap();
    bytes[at] ^= 0x01;
    undetermined(&bytes);
}

#[test]
fn a_flyleaf_in_a_method_this_build_lacks_is_undetermined() {
    let bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()).claims_method(99),
        Member::new("a.txt", b"x"),
    ]);
    undetermined(&bytes);
}

#[test]
fn a_flyleaf_shorter_than_its_recorded_size_is_undetermined() {
    let mut bytes = container("report.pdf", b"pdf");
    let text = flyleaf("report.pdf");
    let local = bytes
        .windows(4)
        .position(|w| w == 0x0403_4B50u32.to_le_bytes())
        .unwrap();
    let recorded = u32::try_from(text.len()).unwrap() + 4;
    put_u32(&mut bytes, local + 18, recorded);
    put_u32(&mut bytes, local + 22, recorded);
    let central = bytes
        .windows(4)
        .position(|w| w == 0x0201_4B50u32.to_le_bytes())
        .unwrap();
    put_u32(&mut bytes, central + 20, recorded);
    put_u32(&mut bytes, central + 24, recorded);
    undetermined(&bytes);
}

#[test]
fn a_flyleaf_whose_deflate_stream_is_corrupt_is_undetermined() {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let text = format!("{}# {}\n", flyleaf("a.txt"), "padding ".repeat(64));
    w.start_file(FLYLEAF_MEMBER, opts).unwrap();
    std::io::Write::write_all(&mut w, text.as_bytes()).unwrap();
    w.start_file("a.txt", opts).unwrap();
    std::io::Write::write_all(&mut w, b"x").unwrap();
    let mut bytes = w.finish().unwrap().into_inner();
    let data = 30 + FLYLEAF_MEMBER.len();
    for b in &mut bytes[data..data + 8] {
        *b = 0xFF;
    }
    undetermined(&bytes);
}

fn break_local_header(bytes: &mut [u8], name: &[u8]) {
    let signature = 0x0403_4b50_u32.to_le_bytes();
    let at = (0..bytes.len() - 30)
        .find(|&at| bytes[at..at + 4] == signature && bytes[at + 30..].starts_with(name))
        .expect("the member's local header");
    bytes[at + 2..at + 4].copy_from_slice(&[0xff, 0xff]);
}

#[test]
fn a_flyleaf_whose_local_header_is_broken_is_undetermined() {
    let mut bytes = container("report.pdf", b"pdf");
    break_local_header(&mut bytes, FLYLEAF_MEMBER.as_bytes());
    undetermined(&bytes);
}

#[test]
fn a_broken_local_header_on_a_member_nobody_reads_has_no_bearing_on_conformance() {
    let mut bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()),
        Member::new("a.txt", b"x"),
        Member::new("notes.txt", b"an extra member"),
    ]);
    break_local_header(&mut bytes, b"notes.txt");
    assert!(
        matches!(verdict(&bytes), Verdict::Conformant),
        "{:?}",
        verdict(&bytes)
    );
}

#[test]
fn a_content_file_whose_local_header_is_broken_is_still_conformant() {
    let mut bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()),
        Member::new("a.txt", b"x"),
    ]);
    break_local_header(&mut bytes, b"a.txt");
    assert!(
        matches!(verdict(&bytes), Verdict::Conformant),
        "{:?}",
        verdict(&bytes)
    );
}

#[test]
fn with_no_unix_mode_the_dos_directory_attribute_makes_a_directory() {
    let mut content = Member::new("a.txt", b"x");
    content.external_attributes = 0x10;
    let bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()),
        content,
    ]);
    match verdict(&bytes) {
        Verdict::NonConformant(m) => assert!(m.to_string().contains("directory"), "{m}"),
        other => panic!("{other:?}"),
    }
    let mut content = Member::new("a.txt", b"x");
    content.external_attributes = 0;
    let bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, flyleaf("a.txt").as_bytes()),
        content,
    ]);
    assert!(matches!(verdict(&bytes), Verdict::Conformant));
}

#[test]
fn a_stored_flyleaf_recording_two_sizes_is_undetermined() {
    let mut bytes = container("report.pdf", b"pdf");
    let central = (0..bytes.len() - 4)
        .find(|&at| bytes[at..at + 4] == 0x0201_4b50_u32.to_le_bytes())
        .unwrap();
    let compressed = u32::from_le_bytes(bytes[central + 20..central + 24].try_into().unwrap());
    put_u32(&mut bytes, central + 20, compressed - 3);
    undetermined(&bytes);

    put_u32(&mut bytes, central + 16, 0);
    put_u32(&mut bytes, central + 20, 0);
    undetermined(&bytes);
}

fn central_record(bytes: &[u8], name: &[u8]) -> usize {
    (0..bytes.len() - 46)
        .find(|&at| {
            bytes[at..at + 4] == 0x0201_4b50_u32.to_le_bytes() && bytes[at + 46..].starts_with(name)
        })
        .expect("the member's central record")
}

#[test]
fn a_flyleaf_whose_deflate_stream_never_ends_is_read_when_every_byte_is_there_and_matches() {
    let text = flyleaf("a.txt");
    let len = u16::try_from(text.len()).unwrap();
    let mut stream = vec![0x00];
    stream.extend_from_slice(&len.to_le_bytes());
    stream.extend_from_slice(&(!len).to_le_bytes());
    stream.extend_from_slice(text.as_bytes());
    let mut bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, &stream).claims_method(8),
        Member::new("a.txt", b"x"),
    ]);
    let crc = crc32fast::hash(text.as_bytes());
    let central = central_record(&bytes, FLYLEAF_MEMBER.as_bytes());
    for (header, at) in [(0, 14), (central, 16)] {
        put_u32(&mut bytes, header + at, crc);
        put_u32(&mut bytes, header + at + 8, u32::from(len));
    }
    assert!(
        matches!(verdict(&bytes), Verdict::Conformant),
        "{:?}",
        verdict(&bytes)
    );
}

#[test]
fn an_empty_flyleaf_whose_local_header_runs_past_the_end_of_the_file_is_undetermined() {
    let mut bytes = raw_zip(&[Member::new(FLYLEAF_MEMBER, b""), Member::new("a.txt", b"x")]);
    put_u16(&mut bytes, 28, 0xFF00);
    undetermined(&bytes);
}

#[test]
fn a_flyleaf_that_inflates_to_a_size_other_than_the_one_recorded_is_undetermined() {
    let text = flyleaf("a.txt");
    let len = u16::try_from(text.len()).unwrap();
    let mut stream = vec![0x01];
    stream.extend_from_slice(&len.to_le_bytes());
    stream.extend_from_slice(&(!len).to_le_bytes());
    stream.extend_from_slice(text.as_bytes());
    let mut bytes = raw_zip(&[
        Member::new(FLYLEAF_MEMBER, &stream).claims_method(8),
        Member::new("a.txt", b"x"),
    ]);
    let crc = crc32fast::hash(text.as_bytes());
    let central = central_record(&bytes, FLYLEAF_MEMBER.as_bytes());
    for (header, at) in [(0, 14), (central, 16)] {
        put_u32(&mut bytes, header + at, crc);
        put_u32(&mut bytes, header + at + 8, u32::from(len));
    }
    assert!(matches!(verdict(&bytes), Verdict::Conformant), "{:?}", verdict(&bytes));
    put_u32(&mut bytes, central + 24, u32::from(len) + 9);
    undetermined(&bytes);
}
