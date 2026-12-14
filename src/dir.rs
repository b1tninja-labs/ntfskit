//! Walking the `$I30` directory index of a directory (rows `ntfs.index.alloc`, and the
//! case-sensitive part of `ntfs.index.lookup`).
//!
//! Built on [`crate::index`] (the parsers), [`crate::fixup`] and [`crate::volume`]. Layout facts
//! come from `docs/sources.md`, "Index structures"; none has been checked against a real volume.
//!
//! # What is built
//!
//! - [`DirIndex`]: an `$INDEX_ROOT` value plus an `$INDEX_ALLOCATION` byte source (anything that is a
//!   [`ByteSource`], so tests can use a plain slice). It reads index records, applies the update
//!   sequence fix-ups to a **copy** with the 512-byte stride ([`fixup::DEFAULT_BLOCK_SIZE`], the
//!   volume default; the 4Kn stride is open in `docs/sources.md`), checks the signature and the
//!   VCN, and walks the tree with an explicit stack (no recursion).
//! - [`Walk`]: in-order listing, each entry once.
//! - [`DirIndex::lookup`] (exact, case-sensitive) and [`DirIndex::lookup_with`] (ordered descent
//!   with a caller-supplied comparator).
//! - [`Directory`] and [`list`]: the same on a [`Volume`], found from a directory's record number.
//!
//! # Not built: row `ntfs.index.lookup` stays open
//!
//! The directory index is sorted by the file-name collation, which folds case with `$UpCase`. That
//! file's layout is **not recorded** in `docs/sources.md`, so nothing here folds case and no
//! `$UpCase` table is guessed. [`DirIndex::lookup_with`] takes the comparison as a parameter so
//! that a case-folding comparator can be plugged in by whoever has read `$UpCase`. Path resolution
//! (`ntfs.path.resolve`) is not here either: it needs the root directory's record number, which is
//! not a sourced fact yet. DOS-only names are **not** suppressed in listings; every entry of the
//! index is yielded.
//!
//! # Order
//!
//! The index is a B-tree whose branch entries carry a key (a file) themselves. For every entry of
//! a node, in order: first the sub-node the entry points to (all of whose keys sort before the
//! entry's key), then the entry itself. The last entry of a node has no key and only a sub-node
//! (keys greater than every key of the node). That is an in-order walk, and with a collation that
//! matches the comparator it yields keys in ascending order. Tests: `listing_is_in_tree_order`.
//!
//! # Choices where the sources are silent
//!
//! - **The VCN unit is unverified.** `docs/sources.md` records only that an entry stores a
//!   "sub-node VCN" and a record stores its "VCN"; it does not say what a VCN counts. The widely
//!   described rule (ntfs-3g and others, not a source recorded here) is: the unit is the cluster
//!   when the index record size is at least the cluster size, and a fixed 512 bytes otherwise.
//!   **That rule is unverified: no recorded source says it.** [`Directory`] applies it with the
//!   512-byte value ([`fixup::DEFAULT_BLOCK_SIZE`]), not the volume's bytes per sector (on a 4Kn
//!   volume the two differ, and nothing recorded says the sector size is the unit);
//!   [`vcn_unit`] takes the small-record unit as a parameter, and [`DirIndex::new`] takes the unit
//!   itself, so the rule can be replaced when a real volume settles it.
//! - A node's branch flag is **not** cross-checked against its entries (whether a leaf may carry a
//!   sub-node VCN is marked unverified in `docs/sources.md`); the entries' own flags decide.
//! - The record the VCN names must lie wholly inside the allocation stream, and its header VCN must
//!   equal the VCN it was reached by; the node's allocated size must fit the record.
//! - A VCN reached twice (a loop, or one node under two parents) is [`Error::Corrupt`]; a tree
//!   deeper than [`MAX_DEPTH`] is [`Error::Limit`].
//! - `$INDEX_ROOT` must be a file-name index (type `0x30`, collation 1); anything else is
//!   [`Error::Unsupported`]. Every key is parsed as a `$FILE_NAME` when its node is read, so one
//!   malformed key makes that node, and the walk that reached it, fail.

use alloc::collections::BTreeSet;
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

use crate::Error;
use crate::attr::AttrType;
use crate::filename::FileName;
use crate::fixup;
use crate::index::{Entries, IndexRecordHeader, IndexRoot, RECORD_HEADER_SIZE};
use crate::record::FileReference;
use crate::source::ByteSource;
use crate::volume::{Stream, Volume};

/// Deepest tree walked, the root counting as depth 1. A crate cap, not a format rule.
pub const MAX_DEPTH: usize = 32;

/// Largest index record accepted, in bytes. A crate cap; the default is 4 KiB.
pub const MAX_RECORD_SIZE: u32 = 1 << 20;

/// Largest `$INDEX_ROOT` value [`Directory::open`] reads. A crate cap; a root is resident.
pub const MAX_ROOT_SIZE: u64 = 1 << 16;

/// The name of the directory index streams: `$I30`.
pub const INDEX_NAME: &str = "$I30";

/// The unit of a VCN: the cluster size when the index record is at least a cluster, otherwise
/// `sector_size`. [`Directory::open`] passes 512 ([`fixup::DEFAULT_BLOCK_SIZE`]) there, whatever
/// the volume's bytes per sector. **Unverified** (see the module documentation).
#[must_use]
pub const fn vcn_unit(index_record_size: u32, cluster_size: u32, sector_size: u32) -> u64 {
    if index_record_size >= cluster_size {
        cluster_size as u64
    } else {
        sector_size as u64
    }
}

/// One entry of a directory index: the file it names and the `$FILE_NAME` key it is filed under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    reference: FileReference,
    key: Vec<u8>,
}

impl DirEntry {
    /// The file the entry refers to.
    #[must_use]
    pub const fn reference(&self) -> FileReference {
        self.reference
    }

    /// The raw key: a `$FILE_NAME` value.
    #[must_use]
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// The key parsed as a `$FILE_NAME`.
    ///
    /// # Errors
    ///
    /// As [`FileName::parse`]; keys are already checked when read, so this does not fail for an
    /// entry a walk produced.
    pub fn file_name(&self) -> Result<FileName<'_>, Error> {
        FileName::parse(&self.key)
    }
}

/// An entry of a node, owned.
#[derive(Debug)]
struct Item {
    reference: u64,
    key: Option<Vec<u8>>,
    sub: Option<u64>,
}

fn items_of(entries: Entries<'_>) -> Result<Vec<Item>, Error> {
    let mut items = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(key) = entry.key {
            FileName::parse(key)?;
        }
        items.push(Item {
            reference: entry.file_reference,
            key: entry.key.map(<[u8]>::to_vec),
            sub: entry.sub_node_vcn,
        });
    }
    Ok(items)
}

/// Loop and depth guard shared by the walk and the lookup.
#[derive(Debug, Default)]
struct Seen(BTreeSet<u64>);

impl Seen {
    fn admit(&mut self, vcn: u64, depth: usize) -> Result<(), Error> {
        if depth >= MAX_DEPTH {
            return Err(Error::Limit("index tree depth"));
        }
        if self.0.insert(vcn) {
            Ok(())
        } else {
            Err(Error::Corrupt("index node reached twice (loop)"))
        }
    }
}

/// A directory index: the root value and the allocation it points into.
#[derive(Debug)]
pub struct DirIndex<'a, A: ByteSource + ?Sized> {
    root: IndexRoot<'a>,
    allocation: Option<&'a A>,
    unit: u64,
}

impl<'a, A: ByteSource + ?Sized> DirIndex<'a, A> {
    /// Open the index whose `$INDEX_ROOT` value is `root_value` and whose `$INDEX_ALLOCATION`
    /// stream (if any) is `allocation`. `vcn_unit` is the byte size one VCN counts (see
    /// [`vcn_unit`]).
    ///
    /// # Errors
    ///
    /// Errors of [`IndexRoot::parse`]; [`Error::Unsupported`] for anything but a file-name index;
    /// [`Error::Invalid`] for a zero unit or an index record size that is zero, not a multiple of
    /// the 512-byte fix-up block or over [`MAX_RECORD_SIZE`].
    pub fn new(
        root_value: &'a [u8],
        allocation: Option<&'a A>,
        vcn_unit: u64,
    ) -> Result<Self, Error> {
        let root = IndexRoot::parse(root_value)?;
        root.require_file_name_index()?;
        let size = root.index_record_size;
        let block = u32::try_from(fixup::DEFAULT_BLOCK_SIZE).unwrap_or(u32::MAX);
        if size == 0 || size % block != 0 || size > MAX_RECORD_SIZE {
            return Err(Error::Invalid("index record size"));
        }
        if vcn_unit == 0 {
            return Err(Error::Invalid("VCN unit"));
        }
        Ok(Self {
            root,
            allocation,
            unit: vcn_unit,
        })
    }

    /// The parsed root.
    #[must_use]
    pub const fn root(&self) -> &IndexRoot<'a> {
        &self.root
    }

    /// Read the index record at `vcn`: bounds, fix-ups, signature, VCN, then its entries.
    fn read_node(&self, vcn: u64) -> Result<Vec<Item>, Error> {
        let allocation = self
            .allocation
            .ok_or(Error::Corrupt("sub-node without an index allocation"))?;
        let size = u64::from(self.root.index_record_size);
        let start = vcn
            .checked_mul(self.unit)
            .ok_or(Error::Corrupt("sub-node VCN outside the allocation"))?;
        let end = start
            .checked_add(size)
            .ok_or(Error::Corrupt("sub-node VCN outside the allocation"))?;
        if end > allocation.len() {
            return Err(Error::Corrupt("sub-node VCN outside the allocation"));
        }
        let len = usize::try_from(size).map_err(|_| Error::Limit("index record"))?;
        let mut buf = vec![0u8; len];
        allocation.read_at(start, &mut buf)?;
        // The array position is in the unfixed header; the fixed-up copy is what gets parsed.
        let raw = IndexRecordHeader::parse(&buf)?;
        fixup::apply(
            &mut buf,
            usize::from(raw.usa_offset),
            usize::from(raw.usa_count),
            fixup::DEFAULT_BLOCK_SIZE,
        )?;
        let header = IndexRecordHeader::parse(&buf)?;
        header.check_vcn(vcn)?;
        let node_end = (RECORD_HEADER_SIZE as u64)
            .checked_add(u64::from(header.node.allocated_size))
            .ok_or(Error::Corrupt("index node allocated size"))?;
        if node_end > size {
            return Err(Error::Corrupt("index node allocated size past the record"));
        }
        items_of(header.entries(&buf))
    }

    /// In-order listing of the whole index. See the module documentation for the order.
    ///
    /// # Errors
    ///
    /// Errors of reading the root's entries; later errors come from the iterator.
    pub fn walk(&self) -> Result<Walk<'_, 'a, A>, Error> {
        let items = items_of(self.root.entries())?;
        Ok(Walk {
            index: self,
            stack: vec![Frame {
                items,
                next: 0,
                descended: false,
            }],
            seen: Seen::default(),
            done: false,
        })
    }

    /// Find the entry whose name equals `name` exactly (UTF-16 code units, case-sensitive).
    ///
    /// This **scans** the tree in order and does not rely on the sort order, because the real order
    /// is the case-folded one: a binary descent can miss a name (`binary_descent_can_miss`). Cost
    /// is linear in the directory. Use [`DirIndex::lookup_with`] for an ordered descent.
    ///
    /// # Errors
    ///
    /// Any error of the walk.
    pub fn lookup(&self, name: &[u16]) -> Result<Option<DirEntry>, Error> {
        for entry in self.walk()? {
            let entry = entry?;
            if entry.file_name()?.name.units().eq(name.iter().copied()) {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    /// Find `name` by ordered descent, comparing with `compare(name, key_name)`.
    ///
    /// At each node the entries are tried in order: `Equal` returns the entry (branch entries are
    /// matches too), `Less` descends into that entry's sub-node (or ends the search at a leaf),
    /// `Greater` moves on, and the last entry descends into its sub-node. The comparator must
    /// agree with the order the index was written in, which for a real volume is the `$UpCase`
    /// folded order; a binary comparator such as `|a, b| a.cmp(b)` is only right for names whose
    /// folded and binary orders agree.
    ///
    /// # Errors
    ///
    /// Errors of reading a node, a loop ([`Error::Corrupt`]) or a tree over [`MAX_DEPTH`]
    /// ([`Error::Limit`]).
    pub fn lookup_with(
        &self,
        name: &[u16],
        compare: impl Fn(&[u16], &[u16]) -> Ordering,
    ) -> Result<Option<DirEntry>, Error> {
        let mut seen = Seen::default();
        let mut items = items_of(self.root.entries())?;
        let mut depth = 1usize;
        let mut units: Vec<u16> = Vec::new();
        loop {
            let mut next = None;
            for item in &items {
                let Some(key) = &item.key else {
                    next = item.sub;
                    break;
                };
                let file_name = FileName::parse(key)?;
                units.clear();
                units.extend(file_name.name.units());
                match compare(name, &units) {
                    Ordering::Equal => {
                        return Ok(Some(DirEntry {
                            reference: FileReference::from_u64(item.reference),
                            key: key.clone(),
                        }));
                    }
                    Ordering::Less => {
                        next = item.sub;
                        break;
                    }
                    Ordering::Greater => {}
                }
            }
            let Some(vcn) = next else {
                return Ok(None);
            };
            seen.admit(vcn, depth)?;
            items = self.read_node(vcn)?;
            depth += 1;
        }
    }
}

#[derive(Debug)]
struct Frame {
    items: Vec<Item>,
    /// Index of the entry being processed.
    next: usize,
    /// Whether that entry's sub-node has been walked.
    descended: bool,
}

/// In-order iterator over a directory index. Yields one `Err` and then ends on any failure.
#[derive(Debug)]
pub struct Walk<'t, 'a, A: ByteSource + ?Sized> {
    index: &'t DirIndex<'a, A>,
    stack: Vec<Frame>,
    seen: Seen,
    done: bool,
}

impl<A: ByteSource + ?Sized> Walk<'_, '_, A> {
    fn step(&mut self) -> Result<Option<DirEntry>, Error> {
        loop {
            let Some(top) = self.stack.last_mut() else {
                return Ok(None);
            };
            let Some(item) = top.items.get_mut(top.next) else {
                self.stack.pop();
                continue;
            };
            if let (Some(vcn), false) = (item.sub, top.descended) {
                top.descended = true;
                self.seen.admit(vcn, self.stack.len())?;
                let items = self.index.read_node(vcn)?;
                self.stack.push(Frame {
                    items,
                    next: 0,
                    descended: false,
                });
                continue;
            }
            let reference = item.reference;
            let key = item.key.take();
            top.next += 1;
            top.descended = false;
            if let Some(key) = key {
                return Ok(Some(DirEntry {
                    reference: FileReference::from_u64(reference),
                    key,
                }));
            }
        }
    }
}

impl<A: ByteSource + ?Sized> Iterator for Walk<'_, '_, A> {
    type Item = Result<DirEntry, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.step() {
            Ok(Some(entry)) => Some(Ok(entry)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }
}

/// A [`Stream`] together with the source it reads from, as a [`ByteSource`].
#[derive(Debug)]
pub struct StreamSource<'v, S: ByteSource> {
    stream: Stream,
    source: &'v S,
}

impl<S: ByteSource> ByteSource for StreamSource<'_, S> {
    fn len(&self) -> u64 {
        self.stream.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > self.stream.size() {
            return Err(Error::Truncated);
        }
        self.stream.read_at(self.source, offset, buf)
    }
}

/// A directory of a [`Volume`]: its `$I30` root value and allocation stream.
#[derive(Debug)]
pub struct Directory<'v, S: ByteSource> {
    root: Vec<u8>,
    allocation: Option<StreamSource<'v, S>>,
    unit: u64,
}

impl<'v, S: ByteSource> Directory<'v, S> {
    /// Open the directory in MFT record `index`. The root and the allocation are found through the
    /// record's `$ATTRIBUTE_LIST` when it has one (see [`Volume::stream_of`]).
    ///
    /// # Errors
    ///
    /// Record, attribute and stream errors; [`Error::Invalid`] when the record is not in use or not
    /// a directory; [`Error::Corrupt`] when it has no `$INDEX_ROOT` named `$I30`;
    /// [`Error::Limit`] for a root over [`MAX_ROOT_SIZE`]; the errors of [`DirIndex::new`].
    pub fn open(volume: &'v Volume<S>, index: u64) -> Result<Self, Error> {
        let record = volume.read_record(index)?;
        if !record.in_use() {
            return Err(Error::Invalid("directory record not in use"));
        }
        if !record.is_directory() {
            return Err(Error::Invalid("record is not a directory"));
        }
        // List-aware: a directory whose index allocation (or root) spilled into an extension record
        // is found through its `$ATTRIBUTE_LIST`, as `Volume::stream_of` does for any other stream.
        let name: Vec<u16> = INDEX_NAME.encode_utf16().collect();
        let root_stream = volume
            .stream_in(&record, index, AttrType::IndexRoot, &name)?
            .ok_or(Error::Corrupt("directory without an $I30 index root"))?;
        if root_stream.size() > MAX_ROOT_SIZE {
            return Err(Error::Limit("index root size"));
        }
        let mut root =
            vec![0u8; usize::try_from(root_stream.size()).map_err(|_| Error::Limit("index root"))?];
        root_stream.read_at(volume.source(), 0, &mut root)?;
        let allocation = volume
            .stream_in(&record, index, AttrType::IndexAllocation, &name)?
            .map(|stream| StreamSource {
                stream,
                source: volume.source(),
            });
        let boot = volume.boot();
        let unit = vcn_unit(
            IndexRoot::parse(&root)?.index_record_size,
            boot.cluster_size(),
            u32::try_from(fixup::DEFAULT_BLOCK_SIZE).unwrap_or(u32::MAX),
        );
        let directory = Self {
            root,
            allocation,
            unit,
        };
        directory.index()?;
        Ok(directory)
    }

    /// The index over this directory's root and allocation.
    ///
    /// # Errors
    ///
    /// As [`DirIndex::new`].
    pub fn index(&self) -> Result<DirIndex<'_, StreamSource<'v, S>>, Error> {
        DirIndex::new(&self.root, self.allocation.as_ref(), self.unit)
    }

    /// Every entry, in tree order.
    ///
    /// # Errors
    ///
    /// Any error of the walk. Memory is proportional to the directory.
    pub fn list(&self) -> Result<Vec<DirEntry>, Error> {
        self.index()?.walk()?.collect()
    }

    /// An exact, case-sensitive lookup; see [`DirIndex::lookup`].
    ///
    /// # Errors
    ///
    /// As [`DirIndex::lookup`].
    pub fn lookup(&self, name: &[u16]) -> Result<Option<DirEntry>, Error> {
        self.index()?.lookup(name)
    }

    /// Ordered lookup with a caller-supplied comparator; see [`DirIndex::lookup_with`].
    ///
    /// # Errors
    ///
    /// As [`DirIndex::lookup_with`].
    pub fn lookup_with(
        &self,
        name: &[u16],
        compare: impl Fn(&[u16], &[u16]) -> Ordering,
    ) -> Result<Option<DirEntry>, Error> {
        self.index()?.lookup_with(name, compare)
    }
}

/// Every entry of the directory in MFT record `index`, in tree order.
///
/// # Errors
///
/// As [`Directory::open`] and [`Directory::list`].
pub fn list<S: ByteSource>(volume: &Volume<S>, index: u64) -> Result<Vec<DirEntry>, Error> {
    Directory::open(volume, index)?.list()
}
