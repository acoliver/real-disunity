use super::{GltfError, image_headers::checked_scratch, images::ImageInput};

// Fixed tables and stream buffers in the decoder.
const CODEC_OVERHEAD: usize = 128 * 1024;

// The default libjpeg progressive script uses about ten scans.
const MAX_PROGRESSIVE_SCANS: usize = 128;

pub(super) struct JpegFrame {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    sampling: [usize; 2],
    progressive: bool,
    selectors: [u8; 3],
    quantization: [u8; 3],
}

impl JpegFrame {
    pub(super) fn check_scratch(&self, encoded: usize, limit: usize) -> Result<(), GltfError> {
        let [w, h] = [self.width as usize, self.height as usize];
        let [mcu_w, mcu_h] = self.sampling.map(|n| n * 8);
        let scratch = (|| {
            let padded_width = w.checked_next_multiple_of(mcu_w)?;
            let mcu_rows = h.div_ceil(mcu_h);
            // Every component is bounded by the largest sampling grid. Each sample plane
            // holds u8s; coefficient planes and rows hold i16s. Sequential decoding can
            // have the old row and its replacement live simultaneously. The MPSC worker
            // can queue a whole scan, so charge all rows even when it runs synchronously.
            let row = padded_width
                .checked_mul(mcu_h)?
                .checked_mul(self.components)?;
            let planes = row.checked_mul(mcu_rows)?;
            let coefficients = if self.progressive {
                planes.checked_mul(2)?
            } else {
                row.checked_mul(4)?
            };
            let queued = planes
                .checked_mul(2)?
                .checked_add(mcu_rows.checked_mul(self.components)?.checked_mul(128)?)?;
            let output = w.checked_mul(h)?.checked_mul(self.components)?;
            let upsample = if self.components == 1 {
                0
            } else {
                // Cargo feature unification can enable one concurrent upsampling task per row.
                output
                    .checked_mul(self.sampling[0])?
                    .checked_add(h.checked_mul(self.components)?.checked_mul(32)?)?
            };
            // Encoded segment copies and the retained ICC segment list also occupy scratch.
            output
                .checked_add(planes)?
                .checked_add(coefficients)?
                .checked_add(queued)?
                .checked_add(upsample)?
                .checked_add(encoded.checked_mul(4)?)?
                .checked_add(CODEC_OVERHEAD)
        })();
        checked_scratch(scratch, limit).map(|_| ())
    }
}

#[derive(Default)]
struct ScanState {
    quantization: [bool; 4],
    dc: [bool; 4],
    ac: [bool; 4],
    seen: [bool; 3],
    avi1: bool,
}

type HeaderResult<T> = Result<T, &'static str>;

impl ScanState {
    fn quantization_tables(&mut self, mut segment: &[u8]) -> HeaderResult<()> {
        while let Some((&table, rest)) = segment.split_first() {
            let size = match table >> 4 {
                0 => 64,
                1 => 128,
                _ => return Err("invalid JPEG quantization table precision"),
            };
            segment = rest
                .get(size..)
                .ok_or("truncated JPEG quantization table")?;
            define(&mut self.quantization, table & 15)?;
        }
        Ok(())
    }

    fn huffman_tables(&mut self, mut segment: &[u8]) -> HeaderResult<()> {
        while !segment.is_empty() {
            let (header, rest) = segment
                .split_first_chunk::<17>()
                .ok_or("truncated JPEG Huffman table")?;
            let count = header[1..].iter().map(|&n| usize::from(n)).sum();
            segment = rest.get(count..).ok_or("truncated JPEG Huffman symbols")?;
            let tables = match header[0] >> 4 {
                0 => &mut self.dc,
                1 => &mut self.ac,
                _ => return Err("invalid JPEG Huffman table class"),
            };
            define(tables, header[0] & 15)?;
        }
        Ok(())
    }

    fn scan(&mut self, frame: &JpegFrame, segment: &[u8]) -> HeaderResult<()> {
        let (&count, rest) = segment.split_first().ok_or("truncated JPEG scan header")?;
        let count = usize::from(count);
        if count == 0 || count > frame.components || rest.len() != count * 2 + 3 {
            return Err("invalid JPEG scan component count or length");
        }
        let (components, spectral) = rest.split_at(count * 2);
        let mut selected = [false; 3];
        for &[selector, tables] in components.as_chunks::<2>().0 {
            let index = frame.selectors[..frame.components]
                .iter()
                .position(|&id| id == selector)
                .ok_or("JPEG scan component is not in the frame")?;
            if selected[index] {
                return Err("JPEG scan repeats a component selector");
            }
            if !frame.progressive && self.seen[index] {
                return Err("JPEG sequential component is scanned twice");
            }
            selected[index] = true;
            self.check_tables(frame, index, tables, spectral)?;
        }
        for (seen, selected) in self.seen.iter_mut().zip(selected) {
            *seen |= selected;
        }
        Ok(())
    }

    fn check_tables(
        &self,
        frame: &JpegFrame,
        index: usize,
        tables: u8,
        spectral: &[u8],
    ) -> HeaderResult<()> {
        if !defined(self.quantization, frame.quantization[index]) {
            return Err("JPEG scan uses an undefined quantization table");
        }
        // Progressive DC and AC bands use different Huffman tables. The pinned
        // decoder also requires the DC table to exist for a DC refinement scan.
        let dc = !frame.progressive || spectral[0] == 0;
        let ac = !frame.progressive || spectral[1] > 0;
        if (dc && !self.huffman_defined(self.dc, tables >> 4))
            || (ac && !self.huffman_defined(self.ac, tables & 15))
        {
            return Err("JPEG scan uses an undefined Huffman table");
        }
        Ok(())
    }

    fn huffman_defined(&self, tables: [bool; 4], index: u8) -> bool {
        // The decoder supplies default luma and chroma tables for AVI1 scans.
        defined(tables, index) || (self.avi1 && index < 2)
    }
}

fn define(tables: &mut [bool; 4], index: u8) -> HeaderResult<()> {
    *tables
        .get_mut(usize::from(index))
        .ok_or("invalid JPEG table index")? = true;
    Ok(())
}

fn defined(tables: [bool; 4], index: u8) -> bool {
    tables.get(usize::from(index)) == Some(&true)
}

// The decoder tolerates extra bytes between segments. Inside scans, stuffed
// bytes and restart markers do not end the scan.
fn next_marker(mut bytes: &[u8], entropy: bool) -> HeaderResult<(u8, &[u8])> {
    loop {
        let offset = bytes
            .iter()
            .position(|&byte| byte == 0xff)
            .ok_or("missing JPEG end marker")?;
        let markers = &bytes[offset + 1..];
        let offset = markers
            .iter()
            .position(|&byte| byte != 0xff)
            .ok_or("truncated JPEG marker")?;
        let (&marker, rest) = markers[offset..]
            .split_first()
            .ok_or("truncated JPEG marker")?;
        if marker == 0x00 || (entropy && matches!(marker, 0xd0..=0xd7)) {
            bytes = rest;
            continue;
        }
        return Ok((marker, rest));
    }
}

fn segment(bytes: &[u8]) -> HeaderResult<(&[u8], &[u8])> {
    let length = u16::from_be_bytes(
        *bytes
            .first_chunk::<2>()
            .ok_or("truncated JPEG segment length")?,
    );
    let (body, next) = bytes
        .split_at_checked(usize::from(length))
        .ok_or("invalid JPEG segment length")?;
    Ok((body.get(2..).ok_or("invalid JPEG segment length")?, next))
}

impl ImageInput<'_> {
    pub(super) fn jpeg_header(&self) -> Result<JpegFrame, GltfError> {
        let mut bytes = self
            .bytes
            .strip_prefix(&[0xff, 0xd8])
            .ok_or_else(|| self.error("missing JPEG SOI marker"))?;
        let mut frame = None;
        let mut scans = ScanState::default();
        let mut entropy = false;
        let mut scan_count = 0;
        loop {
            let (marker, rest) =
                next_marker(bytes, entropy).map_err(|reason| self.error(reason))?;
            if marker == 0xd9 {
                return frame
                    .filter(|_| scans.seen.contains(&true))
                    .ok_or_else(|| self.error("JPEG has no frame or scan"));
            }
            if matches!(marker, 0x01 | 0xd0..=0xd8) {
                return Err(self.error("unexpected JPEG standalone marker"));
            }
            if matches!(marker, 0xde | 0xdf) {
                return Err(self.unsupported("JPEG Hierarchical mode"));
            }
            let (payload, next) = segment(rest).map_err(|reason| self.error(reason))?;
            match marker {
                // The pinned decoder rejects a second or differential frame
                // as Hierarchical; surface it as an unsupported feature here
                // so the header walk reports it before decoding.
                0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                    if frame.is_some() {
                        return Err(self.unsupported("JPEG Hierarchical frames"));
                    }
                    frame = Some(self.jpeg_frame(marker, payload)?);
                }
                0xc4 => scans
                    .huffman_tables(payload)
                    .map_err(|reason| self.error(reason))?,
                0xdb => scans
                    .quantization_tables(payload)
                    .map_err(|reason| self.error(reason))?,
                0xda => {
                    let frame = frame
                        .as_ref()
                        .ok_or_else(|| self.error("JPEG scan precedes frame"))?;
                    scan_count += 1;
                    if frame.progressive && scan_count > MAX_PROGRESSIVE_SCANS {
                        return Err(self.unsupported("JPEG progressive scan count exceeds 128"));
                    }
                    scans
                        .scan(frame, payload)
                        .map_err(|reason| self.error(reason))?;
                }
                0xdc => return Err(self.unsupported("JPEG DNL height marker")),
                0xe0 if payload.starts_with(b"AVI1\0") => scans.avi1 = true,
                _ => {}
            }
            bytes = next;
            entropy = marker == 0xda;
        }
    }

    fn jpeg_frame(&self, marker: u8, segment: &[u8]) -> Result<JpegFrame, GltfError> {
        // jpeg-decoder 0.3.2 computes noninterleaved MCU row offsets in u16.
        const MAX_DIMENSION: u32 = 65_528;
        let Some((&[precision, h0, h1, w0, w1, count], descriptors)) =
            segment.split_first_chunk::<6>()
        else {
            return Err(self.error("truncated JPEG frame header"));
        };
        if marker == 0xc0 && precision != 8 {
            return Err(self.error("invalid baseline JPEG precision"));
        }
        let coding = match marker {
            0xc3 | 0xc7 | 0xcb | 0xcf => Some("lossless JPEG"),
            0xc9 | 0xca | 0xcd | 0xce => Some("arithmetic-coded JPEG"),
            0xc5 | 0xc6 => Some("differential JPEG"),
            _ if precision == 12 => Some("12-bit JPEG"),
            _ if count == 4 => Some("four-component JPEG"),
            _ => None,
        };
        if let Some(coding) = coding {
            return Err(self.unsupported(coding));
        }
        if !matches!(count, 1 | 3) {
            return Err(self.unsupported("JPEG frame component count"));
        }
        if precision != 8 {
            return Err(self.error("invalid JPEG frame precision"));
        }
        let components = usize::from(count);
        if descriptors.len() != components * 3 {
            return Err(self.error("invalid JPEG frame component table"));
        }
        let mut sampling = [1, 1];
        let mut selectors = [0; 3];
        let mut quantization = [0; 3];
        for (index, &[selector, factors, table]) in
            descriptors.as_chunks::<3>().0.iter().enumerate()
        {
            if selectors[..index].contains(&selector) || table > 3 {
                return Err(self.error("invalid JPEG frame component selector or table"));
            }
            selectors[index] = selector;
            quantization[index] = table;
            let factors = [usize::from(factors >> 4), usize::from(factors & 15)];
            if factors.iter().any(|n| !(1..=4).contains(n)) {
                return Err(self.error("invalid JPEG sampling factor"));
            }
            sampling = std::array::from_fn(|axis| sampling[axis].max(factors[axis]));
        }
        let width = u32::from(u16::from_be_bytes([w0, w1]));
        let height = u32::from(u16::from_be_bytes([h0, h1]));
        if height == 0 {
            return Err(self.unsupported("JPEG frame with zero height"));
        }
        if width == 0 {
            return Err(self.error("empty JPEG dimensions"));
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(self.error(&format!("JPEG dimensions must not exceed {MAX_DIMENSION}")));
        }
        Ok(JpegFrame {
            width,
            height,
            components,
            sampling,
            progressive: marker == 0xc2,
            selectors,
            quantization,
        })
    }
}
