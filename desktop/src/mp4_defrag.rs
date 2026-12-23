//! Pure-Rust fragmented MP4 (`ftypdash`) -> flat MP4 (`ftypisom`) defragmenter.
//!
//! Windows Media Foundation's `IMFSourceReaderFromURL` fails to decode samples
//! from fragmented DASH MP4s (`ftypdash` with `moof`/`mdat` pairs). This module
//! rewrites fragmented MP4 files into standard flat `moov` + `mdat` MP4s cached
//! alongside the original (`<stem>.flat.mp4`) using streaming I/O.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct BoxHdr {
    start: u64,
    hdr_size: u64,
    total_size: u64,
    typ: [u8; 4],
}

impl BoxHdr {
    fn payload_start(&self) -> u64 {
        self.start + self.hdr_size
    }
}

#[derive(Clone, Debug, Default)]
struct TrexDefaults {
    sample_description_index: u32,
    default_sample_duration: u32,
    default_sample_size: u32,
    default_sample_flags: u32,
}

#[derive(Clone, Debug)]
struct SampleEntry {
    src_offset: u64,
    size: u32,
    duration: u32,
    cts_offset: i64,
    is_sync: bool,
    sample_desc_index: u32,
}

/// Inspect `path`; if fragmented (`moof` present), convert it to a sibling
/// `.flat.mp4` file atomically and return its path. Otherwise return `path`.
pub fn ensure_flat_mp4(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    let file_len = meta.len();
    if file_len < 16 {
        return Err("MP4 file too small".into());
    }

    let mut reader = BufReader::new(
        File::open(path).map_err(|e| format!("cannot open '{}': {e}", path.display()))?,
    );

    let top_boxes = scan_top_boxes(&mut reader, file_len)?;
    let has_moof = top_boxes.iter().any(|b| &b.typ == b"moof");
    if !has_moof {
        return Ok(path.to_path_buf());
    }

    let flat_path = companion_flat_path(path);
    if let Ok(flat_meta) = std::fs::metadata(&flat_path) {
        if flat_meta.len() > 64 {
            let flat_newer = match (flat_meta.modified(), meta.modified()) {
                (Ok(fm), Ok(sm)) => fm >= sm,
                _ => true,
            };
            if flat_newer {
                return Ok(flat_path);
            }
        }
    }

    defrag_to_file(&mut reader, &top_boxes, &flat_path)?;
    Ok(flat_path)
}

pub fn companion_flat_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    if stem.ends_with(".flat") {
        return path.to_path_buf();
    }
    path.with_file_name(format!("{stem}.flat.mp4"))
}

fn scan_top_boxes<R: Read + Seek>(r: &mut R, file_len: u64) -> Result<Vec<BoxHdr>, String> {
    let mut boxes = Vec::new();
    let mut pos = 0u64;
    r.seek(SeekFrom::Start(0))
        .map_err(|e| format!("seek failed: {e}"))?;

    while pos + 8 <= file_len {
        let mut hdr = [0u8; 8];
        if r.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let typ = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let (hdr_size, total_size) = if size32 == 1 {
            if pos + 16 > file_len {
                break;
            }
            let mut ext = [0u8; 8];
            r.read_exact(&mut ext)
                .map_err(|e| format!("read ext size failed: {e}"))?;
            (16, u64::from_be_bytes(ext))
        } else if size32 == 0 {
            (8, file_len - pos)
        } else {
            (8, size32)
        };

        if total_size < hdr_size || pos + total_size > file_len {
            break;
        }

        boxes.push(BoxHdr {
            start: pos,
            hdr_size,
            total_size,
            typ,
        });
        pos += total_size;
        r.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("seek failed: {e}"))?;
    }

    if boxes.is_empty() {
        return Err("no valid ISO BMFF boxes found".into());
    }
    Ok(boxes)
}

fn read_box_payload<R: Read + Seek>(r: &mut R, b: &BoxHdr) -> Result<Vec<u8>, String> {
    let payload_len = (b.total_size - b.hdr_size) as usize;
    r.seek(SeekFrom::Start(b.payload_start()))
        .map_err(|e| format!("seek box payload failed: {e}"))?;
    let mut buf = vec![0u8; payload_len];
    r.read_exact(&mut buf)
        .map_err(|e| format!("read box payload failed: {e}"))?;
    Ok(buf)
}

struct ChildBox<'a> {
    typ: [u8; 4],
    payload: &'a [u8],
    raw: &'a [u8],
}

fn iter_children(mut data: &[u8]) -> Vec<ChildBox<'_>> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let size32 = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let typ = [data[4], data[5], data[6], data[7]];
        let (hdr_len, total_len) = if size32 == 1 {
            if data.len() < 16 {
                break;
            }
            let sz = u64::from_be_bytes(data[8..16].try_into().unwrap()) as usize;
            (16, sz)
        } else if size32 == 0 {
            (8, data.len())
        } else {
            (8, size32)
        };
        if total_len < hdr_len || total_len > data.len() {
            break;
        }
        out.push(ChildBox {
            typ,
            payload: &data[hdr_len..total_len],
            raw: &data[..total_len],
        });
        data = &data[total_len..];
    }
    out
}

fn defrag_to_file<R: Read + Seek>(
    r: &mut R,
    top_boxes: &[BoxHdr],
    flat_path: &Path,
) -> Result<(), String> {
    let moov_hdr = top_boxes
        .iter()
        .find(|b| &b.typ == b"moov")
        .ok_or_else(|| "fragmented MP4 missing moov box".to_string())?;
    let moov_payload = read_box_payload(r, moov_hdr)?;

    let mut trex_map: HashMap<u32, TrexDefaults> = HashMap::new();
    let mut mvhd_timescale: u32 = 1000;
    for child in iter_children(&moov_payload) {
        if &child.typ == b"mvhd" && child.payload.len() >= 20 {
            let ver = child.payload[0];
            let ts_off = if ver == 1 { 20 } else { 12 };
            if child.payload.len() >= ts_off + 4 {
                let ts = u32::from_be_bytes(child.payload[ts_off..ts_off + 4].try_into().unwrap());
                if ts > 0 {
                    mvhd_timescale = ts;
                }
            }
        } else if &child.typ == b"mvex" {
            for mv_child in iter_children(child.payload) {
                if &mv_child.typ == b"trex" && mv_child.payload.len() >= 24 {
                    let p = mv_child.payload;
                    let tid = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                    trex_map.insert(
                        tid,
                        TrexDefaults {
                            sample_description_index: u32::from_be_bytes([p[8], p[9], p[10], p[11]]),
                            default_sample_duration: u32::from_be_bytes([p[12], p[13], p[14], p[15]]),
                            default_sample_size: u32::from_be_bytes([p[16], p[17], p[18], p[19]]),
                            default_sample_flags: u32::from_be_bytes([p[20], p[21], p[22], p[23]]),
                        },
                    );
                }
            }
        }
    }

    // Collect samples per track_id across all `moof` boxes.
    let mut track_samples: BTreeMap<u32, Vec<SampleEntry>> = BTreeMap::new();
    for b in top_boxes {
        if &b.typ != b"moof" {
            continue;
        }
        let moof_payload = read_box_payload(r, b)?;
        let mut prev_traf_end = b.start;
        for traf in iter_children(&moof_payload) {
            if &traf.typ != b"traf" {
                continue;
            }
            let traf_children = iter_children(traf.payload);
            let Some(tfhd) = traf_children.iter().find(|c| &c.typ == b"tfhd") else {
                continue;
            };
            if tfhd.payload.len() < 8 {
                continue;
            }
            let tp = tfhd.payload;
            let tf_flags = u32::from_be_bytes([0, tp[1], tp[2], tp[3]]);
            let track_id = u32::from_be_bytes([tp[4], tp[5], tp[6], tp[7]]);
            let trex = trex_map.get(&track_id).cloned().unwrap_or(TrexDefaults {
                sample_description_index: 1,
                ..Default::default()
            });

            let mut off = 8usize;
            let mut base_data_offset = if (tf_flags & 0x020000) != 0 {
                b.start
            } else {
                prev_traf_end
            };
            if (tf_flags & 0x000001) != 0 && off + 8 <= tp.len() {
                base_data_offset = u64::from_be_bytes(tp[off..off + 8].try_into().unwrap());
                off += 8;
            }
            let mut def_sdi = trex.sample_description_index.max(1);
            if (tf_flags & 0x000002) != 0 && off + 4 <= tp.len() {
                def_sdi = u32::from_be_bytes(tp[off..off + 4].try_into().unwrap()).max(1);
                off += 4;
            }
            let mut def_dur = trex.default_sample_duration;
            if (tf_flags & 0x000008) != 0 && off + 4 <= tp.len() {
                def_dur = u32::from_be_bytes(tp[off..off + 4].try_into().unwrap());
                off += 4;
            }
            let mut def_size = trex.default_sample_size;
            if (tf_flags & 0x000010) != 0 && off + 4 <= tp.len() {
                def_size = u32::from_be_bytes(tp[off..off + 4].try_into().unwrap());
                off += 4;
            }
            let mut def_flags = trex.default_sample_flags;
            if (tf_flags & 0x000020) != 0 && off + 4 <= tp.len() {
                def_flags = u32::from_be_bytes(tp[off..off + 4].try_into().unwrap());
            }

            let samples_out = track_samples.entry(track_id).or_default();
            let mut trun_cursor = base_data_offset;

            for child in &traf_children {
                if &child.typ != b"trun" || child.payload.len() < 8 {
                    continue;
                }
                let p = child.payload;
                let ver = p[0];
                let flags = u32::from_be_bytes([0, p[1], p[2], p[3]]);
                let sample_count = u32::from_be_bytes([p[4], p[5], p[6], p[7]]) as usize;
                let mut pos = 8usize;

                if (flags & 0x000001) != 0 && pos + 4 <= p.len() {
                    let data_off = i32::from_be_bytes([p[pos], p[pos + 1], p[pos + 2], p[pos + 3]]);
                    pos += 4;
                    trun_cursor = if data_off >= 0 {
                        base_data_offset.saturating_add(data_off as u64)
                    } else {
                        base_data_offset.saturating_sub(data_off.unsigned_abs() as u64)
                    };
                }

                let first_sample_flags = if (flags & 0x000004) != 0 && pos + 4 <= p.len() {
                    let v = u32::from_be_bytes([p[pos], p[pos + 1], p[pos + 2], p[pos + 3]]);
                    pos += 4;
                    Some(v)
                } else {
                    None
                };

                for idx in 0..sample_count {
                    let duration = if (flags & 0x000100) != 0 {
                        if pos + 4 > p.len() {
                            break;
                        }
                        let v = u32::from_be_bytes([p[pos], p[pos + 1], p[pos + 2], p[pos + 3]]);
                        pos += 4;
                        v
                    } else {
                        def_dur
                    };

                    let size = if (flags & 0x000200) != 0 {
                        if pos + 4 > p.len() {
                            break;
                        }
                        let v = u32::from_be_bytes([p[pos], p[pos + 1], p[pos + 2], p[pos + 3]]);
                        pos += 4;
                        v
                    } else {
                        def_size
                    };

                    let sflags = if (flags & 0x000400) != 0 {
                        if pos + 4 > p.len() {
                            break;
                        }
                        let v = u32::from_be_bytes([p[pos], p[pos + 1], p[pos + 2], p[pos + 3]]);
                        pos += 4;
                        v
                    } else if idx == 0 {
                        first_sample_flags.unwrap_or(def_flags)
                    } else {
                        def_flags
                    };

                    let cts_offset = if (flags & 0x000800) != 0 {
                        if pos + 4 > p.len() {
                            break;
                        }
                        let raw = [p[pos], p[pos + 1], p[pos + 2], p[pos + 3]];
                        pos += 4;
                        if ver == 0 {
                            u32::from_be_bytes(raw) as i64
                        } else {
                            i32::from_be_bytes(raw) as i64
                        }
                    } else {
                        0
                    };

                    // Bit 16 (`sample_is_non_sync_sample`) == 0 means sync sample (keyframe).
                    let is_sync = (sflags & 0x0001_0000) == 0;
                    samples_out.push(SampleEntry {
                        src_offset: trun_cursor,
                        size,
                        duration,
                        cts_offset,
                        is_sync,
                        sample_desc_index: def_sdi,
                    });
                    trun_cursor = trun_cursor.saturating_add(size as u64);
                }
            }
            prev_traf_end = trun_cursor;
        }
    }

    let total_payload_bytes: u64 = track_samples
        .values()
        .flatten()
        .map(|s| s.size as u64)
        .sum();
    if total_payload_bytes == 0 {
        return Err("fragmented MP4 contains zero samples".into());
    }

    // Group each track's samples into a contiguous chunk plan per track (1 chunk per track)
    // so output sample data is contiguous and `co64` has exactly 1 entry per track!
    let mut track_mdat_rel_offset: HashMap<u32, u64> = HashMap::new();
    let mut rel_cursor = 0u64;
    for (&tid, samples) in &track_samples {
        track_mdat_rel_offset.insert(tid, rel_cursor);
        let bytes: u64 = samples.iter().map(|s| s.size as u64).sum();
        rel_cursor += bytes;
    }

    let ftyp_box = build_ftyp_box();
    // Pass 1: build moov with dummy chunk offset = 0 to compute exact moov length.
    // (`co64` has fixed 8 bytes per chunk regardless of offset values.)
    let (dummy_moov, _) = build_flat_moov(
        &moov_payload,
        &track_samples,
        &HashMap::new(),
        mvhd_timescale,
    )?;

    // Output `mdat` uses 64-bit extended size header (16 bytes) so offsets never overflow.
    let mdat_payload_start = ftyp_box.len() as u64 + dummy_moov.len() as u64 + 16;
    let mut abs_offsets: HashMap<u32, u64> = HashMap::new();
    for (tid, rel) in &track_mdat_rel_offset {
        abs_offsets.insert(*tid, mdat_payload_start + *rel);
    }

    let (final_moov, _) = build_flat_moov(
        &moov_payload,
        &track_samples,
        &abs_offsets,
        mvhd_timescale,
    )?;
    if final_moov.len() != dummy_moov.len() {
        return Err("internal error: moov length drifted between passes".into());
    }

    let tmp_path = flat_path.with_extension("flat.mp4.tmp");
    {
        let out_file = File::create(&tmp_path)
            .map_err(|e| format!("cannot create '{}': {e}", tmp_path.display()))?;
        let mut w = BufWriter::with_capacity(256 * 1024, out_file);
        w.write_all(&ftyp_box).map_err(|e| e.to_string())?;
        w.write_all(&final_moov).map_err(|e| e.to_string())?;

        // Write 64-bit `mdat` header.
        let mdat_total_len = 16u64 + total_payload_bytes;
        w.write_all(&1u32.to_be_bytes()).map_err(|e| e.to_string())?;
        w.write_all(b"mdat").map_err(|e| e.to_string())?;
        w.write_all(&mdat_total_len.to_be_bytes())
            .map_err(|e| e.to_string())?;

        let mut copy_buf = vec![0u8; 64 * 1024];
        for samples in track_samples.values() {
            for s in samples {
                r.seek(SeekFrom::Start(s.src_offset))
                    .map_err(|e| format!("seek sample failed: {e}"))?;
                let mut rem = s.size as usize;
                while rem > 0 {
                    let take = rem.min(copy_buf.len());
                    r.read_exact(&mut copy_buf[..take])
                        .map_err(|e| format!("read sample failed: {e}"))?;
                    w.write_all(&copy_buf[..take]).map_err(|e| e.to_string())?;
                    rem -= take;
                }
            }
        }
        w.flush().map_err(|e| e.to_string())?;
    }

    if let Err(e) = std::fs::rename(&tmp_path, flat_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(format!("rename flat mp4 failed: {e}"));
    }

    Ok(())
}

fn wrap_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = 8u32 + payload.len() as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(typ);
    out.extend_from_slice(payload);
    out
}

fn build_ftyp_box() -> Vec<u8> {
    let mut p = Vec::with_capacity(24);
    p.extend_from_slice(b"isom");
    p.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    p.extend_from_slice(b"isom");
    p.extend_from_slice(b"iso2");
    p.extend_from_slice(b"avc1");
    p.extend_from_slice(b"mp41");
    wrap_box(b"ftyp", &p)
}

fn build_flat_moov(
    moov_payload: &[u8],
    track_samples: &BTreeMap<u32, Vec<SampleEntry>>,
    track_chunk_offset: &HashMap<u32, u64>,
    mvhd_timescale: u32,
) -> Result<(Vec<u8>, u64), String> {
    let mut max_movie_dur = 0u64;
    let mut children_bytes: Vec<u8> = Vec::new();
    let mut mvhd_pos: Option<usize> = None;

    for child in iter_children(moov_payload) {
        if &child.typ == b"mvex" {
            continue;
        }
        if &child.typ == b"mvhd" {
            mvhd_pos = Some(children_bytes.len());
            children_bytes.extend_from_slice(child.raw);
            continue;
        }
        if &child.typ == b"trak" {
            let (trak_bytes, trak_dur_in_movie_ts) = rebuild_trak(
                child.payload,
                track_samples,
                track_chunk_offset,
                mvhd_timescale,
            )?;
            max_movie_dur = max_movie_dur.max(trak_dur_in_movie_ts);
            children_bytes.extend_from_slice(&trak_bytes);
            continue;
        }
        children_bytes.extend_from_slice(child.raw);
    }

    if let Some(pos) = mvhd_pos {
        patch_mvhd_duration(&mut children_bytes[pos..], max_movie_dur);
    }

    Ok((wrap_box(b"moov", &children_bytes), max_movie_dur))
}

fn patch_mvhd_duration(mvhd_box: &mut [u8], duration: u64) {
    if mvhd_box.len() < 12 {
        return;
    }
    let ver = mvhd_box[8];
    if ver == 0 && mvhd_box.len() >= 28 {
        let d32 = duration.min(u32::MAX as u64) as u32;
        mvhd_box[24..28].copy_from_slice(&d32.to_be_bytes());
    } else if ver == 1 && mvhd_box.len() >= 40 {
        mvhd_box[32..40].copy_from_slice(&duration.to_be_bytes());
    }
}

fn rebuild_trak(
    trak_payload: &[u8],
    track_samples: &BTreeMap<u32, Vec<SampleEntry>>,
    track_chunk_offset: &HashMap<u32, u64>,
    mvhd_timescale: u32,
) -> Result<(Vec<u8>, u64), String> {
    let mut track_id = 1u32;
    let mut mdhd_timescale = 1000u32;
    for c in iter_children(trak_payload) {
        if &c.typ == b"tkhd" && c.payload.len() >= 20 {
            let ver = c.payload[0];
            let off = if ver == 1 { 20 } else { 12 };
            if c.payload.len() >= off + 4 {
                track_id = u32::from_be_bytes(c.payload[off..off + 4].try_into().unwrap());
            }
        } else if &c.typ == b"mdia" {
            for mc in iter_children(c.payload) {
                if &mc.typ == b"mdhd" && mc.payload.len() >= 20 {
                    let ver = mc.payload[0];
                    let off = if ver == 1 { 20 } else { 12 };
                    if mc.payload.len() >= off + 4 {
                        let ts = u32::from_be_bytes(mc.payload[off..off + 4].try_into().unwrap());
                        if ts > 0 {
                            mdhd_timescale = ts;
                        }
                    }
                }
            }
        }
    }

    let empty = Vec::new();
    let samples = track_samples.get(&track_id).unwrap_or(&empty);
    let total_track_dur: u64 = samples.iter().map(|s| s.duration as u64).sum();
    let movie_dur = if mdhd_timescale > 0 {
        total_track_dur.saturating_mul(mvhd_timescale as u64) / (mdhd_timescale as u64)
    } else {
        total_track_dur
    };
    let chunk_offset = track_chunk_offset.get(&track_id).copied().unwrap_or(0);

    let mut out = Vec::new();
    for c in iter_children(trak_payload) {
        if &c.typ == b"tkhd" {
            let mut tk = c.raw.to_vec();
            patch_tkhd_duration(&mut tk, movie_dur);
            out.extend_from_slice(&tk);
        } else if &c.typ == b"mdia" {
            out.extend_from_slice(&rebuild_mdia(
                c.payload,
                samples,
                total_track_dur,
                chunk_offset,
            )?);
        } else {
            out.extend_from_slice(c.raw);
        }
    }
    Ok((wrap_box(b"trak", &out), movie_dur))
}

fn patch_tkhd_duration(tkhd_box: &mut [u8], duration: u64) {
    if tkhd_box.len() < 12 {
        return;
    }
    let ver = tkhd_box[8];
    if ver == 0 && tkhd_box.len() >= 32 {
        let d32 = duration.min(u32::MAX as u64) as u32;
        tkhd_box[28..32].copy_from_slice(&d32.to_be_bytes());
    } else if ver == 1 && tkhd_box.len() >= 44 {
        tkhd_box[36..44].copy_from_slice(&duration.to_be_bytes());
    }
}

fn patch_mdhd_duration(mdhd_box: &mut [u8], duration: u64) {
    if mdhd_box.len() < 12 {
        return;
    }
    let ver = mdhd_box[8];
    if ver == 0 && mdhd_box.len() >= 28 {
        let d32 = duration.min(u32::MAX as u64) as u32;
        mdhd_box[24..28].copy_from_slice(&d32.to_be_bytes());
    } else if ver == 1 && mdhd_box.len() >= 40 {
        mdhd_box[32..40].copy_from_slice(&duration.to_be_bytes());
    }
}

fn rebuild_mdia(
    mdia_payload: &[u8],
    samples: &[SampleEntry],
    total_track_dur: u64,
    chunk_offset: u64,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for c in iter_children(mdia_payload) {
        if &c.typ == b"mdhd" {
            let mut md = c.raw.to_vec();
            patch_mdhd_duration(&mut md, total_track_dur);
            out.extend_from_slice(&md);
        } else if &c.typ == b"minf" {
            out.extend_from_slice(&rebuild_minf(c.payload, samples, chunk_offset)?);
        } else {
            out.extend_from_slice(c.raw);
        }
    }
    Ok(wrap_box(b"mdia", &out))
}

fn rebuild_minf(
    minf_payload: &[u8],
    samples: &[SampleEntry],
    chunk_offset: u64,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for c in iter_children(minf_payload) {
        if &c.typ == b"stbl" {
            out.extend_from_slice(&rebuild_stbl(c.payload, samples, chunk_offset)?);
        } else {
            out.extend_from_slice(c.raw);
        }
    }
    Ok(wrap_box(b"minf", &out))
}

fn rebuild_stbl(
    stbl_payload: &[u8],
    samples: &[SampleEntry],
    chunk_offset: u64,
) -> Result<Vec<u8>, String> {
    let mut stsd_raw: Option<Vec<u8>> = None;
    let mut extra_boxes: Vec<Vec<u8>> = Vec::new();
    for c in iter_children(stbl_payload) {
        match &c.typ {
            b"stsd" => stsd_raw = Some(c.raw.to_vec()),
            b"stts" | b"ctts" | b"stss" | b"stsc" | b"stsz" | b"stco" | b"co64" | b"stz2" => {}
            _ => extra_boxes.push(c.raw.to_vec()),
        }
    }
    let stsd = stsd_raw.ok_or_else(|| "stbl missing stsd box".to_string())?;

    let mut out = Vec::new();
    out.extend_from_slice(&stsd);
    out.extend_from_slice(&build_stts(samples));
    if let Some(ctts) = build_ctts(samples) {
        out.extend_from_slice(&ctts);
    }
    if let Some(stss) = build_stss(samples) {
        out.extend_from_slice(&stss);
    }
    out.extend_from_slice(&build_stsc(samples));
    out.extend_from_slice(&build_stsz(samples));
    out.extend_from_slice(&build_co64(samples, chunk_offset));
    for extra in extra_boxes {
        out.extend_from_slice(&extra);
    }
    Ok(wrap_box(b"stbl", &out))
}

fn build_stts(samples: &[SampleEntry]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for s in samples {
        if let Some(last) = runs.last_mut() {
            if last.1 == s.duration {
                last.0 += 1;
                continue;
            }
        }
        runs.push((1, s.duration));
    }
    let mut p = Vec::with_capacity(8 + runs.len() * 8);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (cnt, delta) in runs {
        p.extend_from_slice(&cnt.to_be_bytes());
        p.extend_from_slice(&delta.to_be_bytes());
    }
    wrap_box(b"stts", &p)
}

fn build_ctts(samples: &[SampleEntry]) -> Option<Vec<u8>> {
    if samples.iter().all(|s| s.cts_offset == 0) {
        return None;
    }
    let has_negative = samples.iter().any(|s| s.cts_offset < 0);
    let ver: u8 = if has_negative { 1 } else { 0 };
    let mut runs: Vec<(u32, i64)> = Vec::new();
    for s in samples {
        if let Some(last) = runs.last_mut() {
            if last.1 == s.cts_offset {
                last.0 += 1;
                continue;
            }
        }
        runs.push((1, s.cts_offset));
    }
    let mut p = Vec::with_capacity(8 + runs.len() * 8);
    p.push(ver);
    p.extend_from_slice(&[0u8; 3]);
    p.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (cnt, off) in runs {
        p.extend_from_slice(&cnt.to_be_bytes());
        if ver == 1 {
            p.extend_from_slice(&(off as i32).to_be_bytes());
        } else {
            p.extend_from_slice(&(off as u32).to_be_bytes());
        }
    }
    Some(wrap_box(b"ctts", &p))
}

fn build_stss(samples: &[SampleEntry]) -> Option<Vec<u8>> {
    let all_sync = samples.iter().all(|s| s.is_sync);
    if all_sync || samples.is_empty() {
        return None;
    }
    let sync_indices: Vec<u32> = samples
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_sync)
        .map(|(i, _)| (i + 1) as u32)
        .collect();
    if sync_indices.is_empty() {
        return None;
    }
    let mut p = Vec::with_capacity(8 + sync_indices.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(sync_indices.len() as u32).to_be_bytes());
    for idx in sync_indices {
        p.extend_from_slice(&idx.to_be_bytes());
    }
    Some(wrap_box(b"stss", &p))
}

fn build_stsc(samples: &[SampleEntry]) -> Vec<u8> {
    if samples.is_empty() {
        let mut p = Vec::with_capacity(8);
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes());
        return wrap_box(b"stsc", &p);
    }
    let sdi = samples[0].sample_desc_index.max(1);
    let mut p = Vec::with_capacity(20);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    p.extend_from_slice(&sdi.to_be_bytes());
    wrap_box(b"stsc", &p)
}

fn build_stsz(samples: &[SampleEntry]) -> Vec<u8> {
    let mut p = Vec::with_capacity(12 + samples.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for s in samples {
        p.extend_from_slice(&s.size.to_be_bytes());
    }
    wrap_box(b"stsz", &p)
}

fn build_co64(samples: &[SampleEntry], chunk_offset: u64) -> Vec<u8> {
    if samples.is_empty() {
        let mut p = Vec::with_capacity(8);
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes());
        return wrap_box(b"co64", &p);
    }
    let mut p = Vec::with_capacity(16);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(&chunk_offset.to_be_bytes());
    wrap_box(b"co64", &p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_synthetic_ftypdash_to_flat_isom_with_valid_offsets() {
        // Build minimal synthetic ftypdash + moov(mvhd + mvex(trex) + trak(tkhd + mdia(mdhd + minf(stbl(stsd)))))
        // + moof(mfhd + traf(tfhd + trun)) + mdat.
        let mut ftyp = Vec::new();
        ftyp.extend_from_slice(b"dash");
        ftyp.extend_from_slice(&0u32.to_be_bytes());
        ftyp.extend_from_slice(b"iso6");
        ftyp.extend_from_slice(b"mp41");
        let ftyp_box = wrap_box(b"ftyp", &ftyp);

        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        let mut trex = vec![0u8; 24];
        trex[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex[8..12].copy_from_slice(&1u32.to_be_bytes());
        trex[12..16].copy_from_slice(&1000u32.to_be_bytes());
        let mvex = wrap_box(b"mvex", &wrap_box(b"trex", &trex));

        let mut tkhd = vec![0u8; 84];
        tkhd[12..16].copy_from_slice(&1u32.to_be_bytes());
        let mut mdhd = vec![0u8; 24];
        mdhd[12..16].copy_from_slice(&30000u32.to_be_bytes());
        let stsd = wrap_box(b"stsd", &[0u8; 16]);
        let stbl = wrap_box(b"stbl", &stsd);
        let minf = wrap_box(b"minf", &stbl);
        let mut mdia_p = wrap_box(b"mdhd", &mdhd);
        mdia_p.extend_from_slice(&minf);
        let mdia = wrap_box(b"mdia", &mdia_p);
        let mut trak_p = wrap_box(b"tkhd", &tkhd);
        trak_p.extend_from_slice(&mdia);
        let trak = wrap_box(b"trak", &trak_p);

        let mut moov_p = wrap_box(b"mvhd", &mvhd);
        moov_p.extend_from_slice(&mvex);
        moov_p.extend_from_slice(&trak);
        let moov_box = wrap_box(b"moov", &moov_p);

        // Build moof with default_base_is_moof (0x020000), sample_count=2
        let mfhd = wrap_box(b"mfhd", &[0u8; 8]);
        let mut tfhd_p = vec![0u8; 8];
        tfhd_p[0..4].copy_from_slice(&0x020000u32.to_be_bytes());
        tfhd_p[4..8].copy_from_slice(&1u32.to_be_bytes());
        let tfhd = wrap_box(b"tfhd", &tfhd_p);

        // trun v1: data_offset + first_sample_flags + sample_size + ctts
        // Placeholder data_offset at offset 8 inside trun payload; fill after moof size known.
        let mut trun_p = Vec::new();
        let trun_flags: u32 = 0x0100_0000 | 0x000001 | 0x000200 | 0x000800 | 0x000400;
        trun_p.extend_from_slice(&trun_flags.to_be_bytes());
        trun_p.extend_from_slice(&2u32.to_be_bytes()); // 2 samples
        let data_off_idx = trun_p.len();
        trun_p.extend_from_slice(&0i32.to_be_bytes());
        // Sample 0: size=4, flags=0 (sync), cts=500
        trun_p.extend_from_slice(&4u32.to_be_bytes());
        trun_p.extend_from_slice(&0u32.to_be_bytes());
        trun_p.extend_from_slice(&500i32.to_be_bytes());
        // Sample 1: size=5, flags=0x00010000 (non-sync), cts=-200
        trun_p.extend_from_slice(&5u32.to_be_bytes());
        trun_p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        trun_p.extend_from_slice(&(-200i32).to_be_bytes());

        let traf_dummy = {
            let mut tp = tfhd.clone();
            tp.extend_from_slice(&wrap_box(b"trun", &trun_p));
            wrap_box(b"traf", &tp)
        };
        let moof_len = 8 + mfhd.len() + traf_dummy.len();
        let mdat_data_offset = (moof_len + 8) as i32;
        trun_p[data_off_idx..data_off_idx + 4].copy_from_slice(&mdat_data_offset.to_be_bytes());

        let mut traf_p = tfhd;
        traf_p.extend_from_slice(&wrap_box(b"trun", &trun_p));
        let mut moof_p = mfhd;
        moof_p.extend_from_slice(&wrap_box(b"traf", &traf_p));
        let moof_box = wrap_box(b"moof", &moof_p);

        let payload = b"AAAA12345";
        let mdat_box = wrap_box(b"mdat", payload);

        let mut raw = Vec::new();
        raw.extend_from_slice(&ftyp_box);
        raw.extend_from_slice(&moov_box);
        raw.extend_from_slice(&moof_box);
        raw.extend_from_slice(&mdat_box);

        let dir = std::env::temp_dir().join("morible_mp4_defrag_test");
        let _ = std::fs::create_dir_all(&dir);
        let src = dir.join("sample_vv.mp4");
        let flat = companion_flat_path(&src);
        let _ = std::fs::remove_file(&flat);
        std::fs::write(&src, &raw).unwrap();

        let out_path = ensure_flat_mp4(&src).expect("defrag failed");
        assert_eq!(out_path, flat);
        let out_bytes = std::fs::read(&out_path).unwrap();
        assert_eq!(&out_bytes[8..12], b"isom");

        let mut cur = std::io::Cursor::new(&out_bytes);
        let boxes = scan_top_boxes(&mut cur, out_bytes.len() as u64).unwrap();
        assert!(!boxes.iter().any(|b| &b.typ == b"moof"));
        let mdat = boxes.iter().find(|b| &b.typ == b"mdat").unwrap();
        let mdat_p = read_box_payload(&mut cur, mdat).unwrap();
        assert_eq!(&mdat_p[..], payload);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
