use super::{Error, Result, invalid};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, Read},
    path::Path,
};
use zip::ZipArchive;

/// Default and hard decompression limits (matching conservative OOXML bounds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    compressed: u64,
    expanded: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            compressed: 64 * 1024 * 1024,
            expanded: 256 * 1024 * 1024,
        }
    }
}

impl Limits {
    pub fn new(compressed: Option<u64>, expanded: Option<u64>) -> Result<Self> {
        let defaults = Self::default();
        let x = Self {
            compressed: compressed.unwrap_or(defaults.compressed),
            expanded: expanded.unwrap_or(defaults.expanded),
        };
        if x.compressed == 0
            || x.expanded == 0
            || x.compressed > 512 * 1024 * 1024
            || x.expanded > 512 * 1024 * 1024
        {
            return Err(Error::Request("package limits must be 1..512 MiB".into()));
        }
        Ok(x)
    }
}

pub(crate) fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let f = File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.len() > max {
        return Err(invalid("source is not a bounded regular file"));
    }
    let mut bytes = Vec::new();
    f.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(invalid("compressed size limit exceeded"));
    }
    Ok(bytes)
}

pub(crate) struct Package {
    bytes: Vec<u8>,
    pub(crate) parts: BTreeMap<String, Vec<u8>>,
}

impl Package {
    pub(crate) fn read(path: &Path, limits: Limits) -> Result<Self> {
        Self::from_bytes(read_bounded(path, limits.compressed)?, limits)
    }

    pub(crate) fn from_bytes(bytes: Vec<u8>, limits: Limits) -> Result<Self> {
        if bytes.len() as u64 > limits.compressed {
            return Err(invalid("compressed size limit exceeded"));
        }
        let mut zip = ZipArchive::new(Cursor::new(&bytes)).map_err(|err| match err {
            zip::result::ZipError::InvalidArchive(_) => {
                invalid("not an .xlsx (OOXML) file; legacy .xls is not supported, save it as .xlsx in Excel")
            }
            other => Error::Zip(other),
        })?;
        if zip.len() > 10000 {
            return Err(invalid("package has more than 10000 parts"));
        }
        let mut parts = BTreeMap::new();
        let mut total = 0u64;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let name = entry.name().to_owned();
            if entry.enclosed_name().is_none()
                || name.contains('\\')
                || name.split('/').any(|p| p == ".." || p == ".")
                || parts.contains_key(&name)
            {
                return Err(invalid("unsafe or duplicate ZIP part"));
            }
            if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                return Err(invalid("symlink ZIP parts are not supported"));
            }
            total = total
                .checked_add(entry.size())
                .ok_or_else(|| invalid("expanded size overflow"))?;
            if total > limits.expanded {
                return Err(invalid("cumulative expanded size limit exceeded"));
            }
            let mut data = Vec::new();
            (&mut entry)
                .take(limits.expanded + 1)
                .read_to_end(&mut data)?;
            if data.len() as u64 != entry.size() {
                return Err(invalid("ZIP entry length mismatch"));
            }
            parts.insert(name, data);
        }
        drop(zip);
        Ok(Self { bytes, parts })
    }

    pub(crate) fn sha(&self) -> String {
        sha(&self.bytes)
    }

    pub(crate) fn xml(&self, name: &str) -> Result<super::xml::Document> {
        let bytes = self
            .parts
            .get(name)
            .ok_or_else(|| invalid(format!("missing part: {name}")))?;
        super::xml::parse(
            std::str::from_utf8(bytes).map_err(|_| invalid("non UTF-8 XML is unsupported"))?,
        )
        .map_err(invalid)
    }
}
