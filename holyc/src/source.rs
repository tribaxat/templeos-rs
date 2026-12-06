//! Splits a source file into its text and the DolDoc binary records that follow it.
//! Port of the record loop in `DocLoad`, Adam/DolDoc/DocFile.HC:12-26.
use alloc::vec::Vec;

/// One binary record (`CDocBin`, Kernel/KernelA.HH:1118), referred to from the text by `BI=num`.
#[derive(Debug, PartialEq)]
pub struct Bin<'a> {
    pub num: u32,
    pub flags: u32,
    pub use_cnt: u32,
    pub data: &'a [u8],
}

#[derive(Debug, PartialEq)]
pub struct Source<'a> {
    /// Everything before the first NUL.
    pub text: &'a [u8],
    pub bins: Vec<Bin<'a>>,
}

const HEADER: usize = 16;

pub fn split(file: &[u8]) -> Result<Source<'_>, &'static str> {
    let text_len = file.iter().position(|&b| b == 0).unwrap_or(file.len());
    let mut rest = file.get(text_len + 1..).unwrap_or(&[]);
    let mut bins = Vec::new();
    // Fewer than 16 trailing bytes are ignored, as in the original.
    while let Some((head, tail)) = rest.split_at_checked(HEADER) {
        let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let (data, tail) = tail
            .split_at_checked(word(8) as usize)
            .ok_or("binary record runs past the end of the file")?;
        bins.push(Bin {
            num: word(0),
            flags: word(4),
            use_cnt: word(12),
            data,
        });
        rest = tail;
    }
    Ok(Source {
        text: &file[..text_len],
        bins,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_records() {
        let mut f = b"I64 i;\n\0".to_vec();
        f.extend([
            7, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0, 2, 0, 0, 0, 0xAA, 0xBB, 0xCC,
        ]);
        f.extend([0; 5]); // short tail, ignored
        let s = split(&f).unwrap();
        assert_eq!(s.text, b"I64 i;\n");
        assert_eq!(
            s.bins,
            [Bin {
                num: 7,
                flags: 1,
                use_cnt: 2,
                data: &[0xAA, 0xBB, 0xCC]
            }]
        );
    }

    #[test]
    fn plain_text_and_truncated_record() {
        assert_eq!(
            split(b"x").unwrap(),
            Source {
                text: b"x",
                bins: Vec::new()
            }
        );
        let mut f = b"x\0".to_vec();
        f.extend([1, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 1, 0, 0, 0, 1, 2]);
        assert!(split(&f).is_err());
    }
}
