//! Where the volume's bytes come from: a window of a raw image file, or (feature `image`) a GPT
//! partition of a VHDX. Always read-only, always by position.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use ntfskit::{ByteSource, Error};

use crate::Failure;

/// Why a positioned read failed.
pub enum ReadFail {
    /// The file ended first.
    Truncated,
    /// The operating system refused.
    Io,
}

/// A file opened read-only and read by position. Nothing here writes or moves a shared cursor.
pub struct PosFile {
    file: File,
    len: u64,
}

impl PosFile {
    pub fn open(path: &Path) -> Result<Self, Failure> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE: never block a running host.
            options.share_mode(7);
        }
        let file = options
            .open(path)
            .map_err(|e| Failure::io(format!("cannot open {}: {e}", path.display())))?;
        let meta = file
            .metadata()
            .map_err(|e| Failure::io(format!("cannot stat {}: {e}", path.display())))?;
        if !meta.is_file() {
            return Err(Failure::io(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        Ok(Self {
            file,
            len: meta.len(),
        })
    }

    pub const fn len(&self) -> u64 {
        self.len
    }

    fn read_some(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        #[cfg(not(any(windows, unix)))]
        compile_error!(
            "ntfskit-cli reads by position and supports only Windows (seek_read) and Unix (read_at) targets"
        );
        #[cfg(windows)]
        {
            std::os::windows::fs::FileExt::seek_read(&self.file, buf, offset)
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::FileExt::read_at(&self.file, buf, offset)
        }
    }

    /// Fill `buf` from `offset`, or say why not.
    pub fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ReadFail> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(ReadFail::Truncated)?;
        if end > self.len {
            return Err(ReadFail::Truncated);
        }
        let mut done = 0usize;
        while done < buf.len() {
            match self.read_some(&mut buf[done..], offset + done as u64) {
                Ok(0) => return Err(ReadFail::Truncated),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(ReadFail::Io),
            }
        }
        Ok(())
    }
}

/// A window of a raw image file.
pub struct FileSource {
    file: PosFile,
    base: u64,
    len: u64,
}

impl FileSource {
    /// Expose `length` bytes (default: the rest of the file) from `offset`.
    fn open(path: &Path, offset: u64, length: Option<u64>) -> Result<Self, Failure> {
        let file = PosFile::open(path)?;
        let available = file
            .len()
            .checked_sub(offset)
            .ok_or_else(|| Failure::usage("--offset is past the end of the file"))?;
        let len = match length {
            Some(n) if n > available => {
                return Err(Failure::usage("--length runs past the end of the file"));
            }
            Some(n) => n,
            None => available,
        };
        Ok(Self {
            file,
            base: offset,
            len,
        })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > self.len {
            return Err(Error::Truncated);
        }
        // `end <= len` and `base + len` was checked against the file length at open.
        self.file
            .read_exact_at(self.base + offset, buf)
            .map_err(|e| match e {
                ReadFail::Truncated => Error::Truncated,
                ReadFail::Io => Error::Source,
            })
    }
}

/// Which GPT entry `--partition` names (only read with the `image` feature).
#[cfg_attr(not(feature = "image"), allow(dead_code))]
#[derive(Clone, Copy)]
pub enum PartSel {
    /// The Nth used entry, counting from 1.
    Nth(u32),
    /// The largest used entry.
    Largest,
}

/// What the command line says about where the volume is.
pub struct Selector {
    pub image: Option<PathBuf>,
    pub vhdx: Option<PathBuf>,
    pub partition: Option<PartSel>,
    pub offset: u64,
    pub length: Option<u64>,
}

/// The volume's bytes.
pub enum Source {
    File(FileSource),
    #[cfg(feature = "image")]
    Partition(Box<crate::image::Partition>),
}

impl Source {
    /// Where the volume starts inside the image file or virtual disk.
    pub const fn start(&self) -> u64 {
        match self {
            Self::File(f) => f.base,
            #[cfg(feature = "image")]
            Self::Partition(p) => p.offset(),
        }
    }
}

impl ByteSource for Source {
    fn len(&self) -> u64 {
        match self {
            Self::File(f) => ByteSource::len(f),
            #[cfg(feature = "image")]
            Self::Partition(p) => ByteSource::len(&**p),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        match self {
            Self::File(f) => f.read_at(offset, buf),
            #[cfg(feature = "image")]
            Self::Partition(p) => p.read_at(offset, buf),
        }
    }
}

/// Open the source the selector names.
pub fn open(sel: &Selector) -> Result<Source, Failure> {
    if let Some(vhdx) = &sel.vhdx {
        #[cfg(feature = "image")]
        {
            let part = sel.partition.unwrap_or(PartSel::Largest);
            return crate::image::open(vhdx, part).map(|p| Source::Partition(Box::new(p)));
        }
        #[cfg(not(feature = "image"))]
        {
            let _ = vhdx;
            return Err(Failure::usage(
                "--vhdx needs a build with the `image` feature",
            ));
        }
    }
    let image = sel
        .image
        .as_deref()
        .ok_or_else(|| Failure::usage("no image given"))?;
    FileSource::open(image, sel.offset, sel.length).map(Source::File)
}
