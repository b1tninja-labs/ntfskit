# ntfskit sources: what the specification spine is, and is not

Written 2026-12-04 (M0). **Read** means the text was read for this project; **unread** means present but not read;
**not found** means a search found nothing.

## The honest answer

**No citable normative source for the NTFS on-disk format exists in the corpus, and Microsoft publishes none.** What
Microsoft does publish is the *programming-surface* view of NTFS, and from it only a thin sliver is usable as an anchor:

- [MS-FSCC] names the attribute types, the reserved system files and the file attributes, and says how the file ID is
  built from an MFT index. It gives **no attribute type codes, no on-disk layout, no record header, no boot sector, no
  run-list encoding and no index structure**.
- [MS-FSA] mentions the MFT, `$I30` and `$INDEX_ALLOCATION` only as behaviour of the API. No layout.
- [MS-DTYP] has no NTFS content (zero occurrences of "NTFS" in `ms-dtyp.json`).

Every structure the reader will actually parse (boot sector, file record, fix-ups, attribute headers, data runs,
`$FILE_NAME`, index root and allocation, attribute list) therefore rests on **secondary** documentation written by
third parties by observation. A roadmap row anchored on one of those is marked `[secondary]` in `ROADMAP.md`. No
row is anchored on an implementation (source code of NTFS-3G, the Linux kernel or libfsntfs was not read, see below).

Classes used below: **N** normative (a Microsoft Open Specification that states the thing), **S** secondary (a
third-party format document), **I** implementation (code; may be read to resolve a doubt, never wrapped or copied).

## How the corpus was reached

- `openspecs` MCP tools (`openspecs_search`, `openspecs_read`, `openspecs_outline`): MS-FSCC pages are served. MS-FSA is
  **not** served by the sqlite (a search with `doc` = MS-FSA returned nothing), so MS-FSA, MS-FSCC glossary text and MS-XCA
  were read from the extractions `D:\reference\msos\extracted\ms-fsa.json`, `ms-fscc.json`, `ms-xca.json` (the `sections`
  array; read with Python in isolated mode, output to the console only, nothing written to the repository).
- `D:\reference`: name search for `*ntfs*` found no file. A search of `ecma/` and `iso/` file names found nothing for
  NTFS (ECMA-167 is UDF, not NTFS). The `msos` extractions that mention NTFS are the protocol documents listed above plus
  MS-BKUP, MS-FSMOD and others; none was read for layout content, since none states one.
- Secondary documents were read **over the web through a page-fetch tool** (a subagent using WebFetch). Two caveats
  apply to everything below that is marked S: the fetch tool returns page text, in places through a model-extracted
  summary rather than verbatim; and the pages were not compared against a real volume in this session. The libfsntfs
  raw file was read verbatim in its first 79,736 characters of 136,962; the rest (the `$ObjID` and later attribute
  sections, the `$Secure`, `$UpCase` and reparse sections) is **unread**.

## Sources

| Id | Source | Class | State |
|---|---|---|---|
| FSCC | [MS-FSCC] File System Control Codes, `D:\reference\msos` and openspecs | N, for names and the file ID only | **Read:** 1.1 glossary ("file record segment"), 2.1.9, 2.1.10 (file IDs, via the Appendix B notes 10 and 11), 2.3.22, 2.4.9, 2.3.67, 2.6, 5.1, 5.2, 5.3, 5.5. Appendix B notes on resident files (2.3.29, 2.4.4) seen in search hits only |
| FSA | [MS-FSA] File System Algorithms, `ms-fsa.json` | N, behaviour only | **Searched** for MFT, resident, `$I30`, `$INDEX_ROOT`, "attribute list", "master file table": only note texts about the 48-bit MFT index and `$I30`/`$INDEX_ALLOCATION` stream names. No layout |
| DTYP | [MS-DTYP] | none for NTFS | Searched; zero NTFS content. Its FILETIME definition is the likely anchor for timestamps (**unread** for this project) |
| XCA | [MS-XCA] 2.5 LZNT1 (outline: 2.5.1 buffer format, chunks, flag groups, data elements) | N for the LZNT1 compression algorithm | **Outline only; body unread.** This is the anchor for `ntfs.read.compressed`, but it says nothing about how NTFS arranges compression units (that part is S) |
| WININT / NTFSWORKS | `[WININTERNALS]` chapter 12 and `[MSFT-NTFSWorks]`, cited by MS-FSCC 5.2 | S | **Not found** under `D:\reference`; not read |
| LIBFSNTFS | Joachim Metz, *New Technologies File System (NTFS)*, libyal/libfsntfs `documentation/New Technologies File System (NTFS).asciidoc`; revision history to 0.0.28, January 2025; copyright 2009-2025; GNU FDL 1.3 or later | S | **Read** (see "Reading notes"). URLs: the GitHub blob page and `raw.githubusercontent.com/libyal/libfsntfs/main/documentation/New%20Technologies%20File%20System%20(NTFS).asciidoc` |
| FLATCAP | Richard Russon, *NTFS Documentation* v0.6, Linux-NTFS project, `https://flatcap.github.io/linux-ntfs/ntfs/`; copyright 1996-2004; GNU FDL 1.3 or later with invariant sections "Help - Thanks" | S | **Read**, pages listed below. Older (2004 and NTFS 3.x era); it marks several fields unknown and contains FIXMEs |
| NTFS-3G, Linux `fs/ntfs3`, libfsntfs code | open source implementations | I | **Not read.** Allowed only to settle a doubt in the S text, and a decision that rests on one must be written here with the file and what it showed |

URLs read, in full unless noted:

- `https://github.com/libyal/libfsntfs/blob/main/documentation/New%20Technologies%20File%20System%20(NTFS).asciidoc`
  (first 39,879 of 64,834 characters verbatim, the rest through a summary: **treat the sections that came through the
  summary as unread**), and the raw file above (verbatim to character 79,736).
- `https://flatcap.github.io/linux-ntfs/ntfs/` (index), `concepts/index.html`, `attributes/index.html`,
  `help/license.html`, `concepts/file_record.html`, `attribute_header.html`, `data_runs.html`, `file_reference.html`,
  `fixup.html`, `index_record.html`, `index_entry.html`, `node_header.html`, `compression.html`,
  `attributes/file_name.html`, `standard_information.html`, `index_root.html`, `index_allocation.html`,
  `attribute_list.html`, `files/boot.html`.
- The flatcap index pages `files/index.html` and the other `files/` pages ($MFT, $UpCase, $Volume and so on) were **not read**.

## What Microsoft states (class N, all read)

- File record segment: "a record in the master file table that contains attributes for a specific file on an NTFS
  volume", and the glossary says it "is always 1,024 bytes" (FSCC 1.1). **This contradicts the format documents**, which
  take the record size from the boot sector (it can be 4,096 bytes on a 4Kn volume). It is a Windows-version note in a
  glossary, not a layout rule; `ntfs.boot.geometry` treats the boot sector as the source and records the conflict.
- File ID: the low 48 bits are the index of the file's primary MFT record and the next 16 bits a sequence number; for
  the 128-bit form the high 64 bits MUST be zero (FSCC 2.1.9 and 2.1.10 notes; FSA note on 2.1.5.1.1).
- Attribute type **names** (FSCC 5.2): `$ATTRIBUTE_LIST`, `$BITMAP`, `$DATA`, `$EA`, `$EA_INFORMATION`, `$FILE_NAME`,
  `$INDEX_ALLOCATION`, `$INDEX_ROOT`, `$LOGGED_UTILITY_STREAM`, `$OBJECT_ID`, `$PROPERTY_SET` (obsolete),
  `$REPARSE_POINT`, `$SECURITY_DESCRIPTOR`, `$STANDARD_INFORMATION`, `$SYMBOLIC_LINK` (obsolete), `$TXF_DATA`,
  `$VOLUME_INFORMATION`, `$VOLUME_NAME`, `$VOLUME_VERSION` (obsolete). **No codes.**
- Streams (FSCC 5.1, 5.5): the default stream of a file is `$DATA` with an empty name; a directory's default stream is
  `$INDEX_ALLOCATION` named `$I30`; stream types are `$DATA`, `$INDEX_ALLOCATION`, `$BITMAP`.
- Reserved names in the root (FSCC 5.3): `$Mft`, `$MftMirr` ("a backup copy of the first 4 records of the MFT"),
  `$LogFile`, `$Volume`, `$AttrDef`, `$Bitmap`, `$Boot`, `$BadClus`, `$Secure`, `$UpCase`, `$Extend`, and the entries under
  `$Extend`. **No MFT record numbers are given.**
- File attribute values (FSCC 2.6): READONLY 0x1, HIDDEN 0x2, SYSTEM 0x4, DIRECTORY 0x10, ARCHIVE 0x20, SPARSE_FILE
  0x200, REPARSE_POINT 0x400, COMPRESSED 0x800, ENCRYPTED 0x4000, and others. These are the API values; **that the on-disk
  `$FILE_NAME` and `$STANDARD_INFORMATION` flag fields use the same bits is stated only by the S documents** (libfsntfs
  says the DOS flags are shared).
- Volume data (FSCC 2.3.22 `NTFS_VOLUME_DATA_BUFFER`): names BytesPerSector, BytesPerCluster, BytesPerFileRecordSegment,
  MftStartLcn, Mft2StartLcn as quantities of an NTFS volume. These are a query result, not the boot sector.
- Compression (FSCC 2.4.9, 2.3.67): the only format is `COMPRESSION_FORMAT_LZNT1` (0x0002); unit, chunk and cluster
  shifts are "implementation-defined" in the query structure, and "each successfully compressed compression unit MUST
  occupy at least one cluster less than the uncompressed" unit.
- Resident data (FSCC 2.3.29 note): a file system MAY keep data in the file's record and then it has no extents.

## What the secondary documents state (class S)

All offsets are bytes, little-endian assumed (**the byte order is not stated in the pages read; it is the only one
consistent with the field sizes and the FILETIME and sector values, and must be confirmed on a real image**).
Quantities marked "FC" come from FLATCAP, "LF" from LIBFSNTFS.

### Boot sector (LF 4; FC `files/boot.html`)

512 bytes. 0: jump (3). 3: "NTFS    " (8). 11: bytes per sector (2). 13: sectors per cluster (1). 14 to 20 and 22 to 23, 28 to
39: BPB fields that must be 0 or are unused. 21: media descriptor. 40: total sectors (8). 48: MFT cluster number (8).
56: MFT mirror cluster number (8). 64: MFT record size (1 byte in LF; FC shows a 4-byte field at 0x40 "clusters per
MFT record"). 68: index record size (same encoding). 72: volume serial (8). 510: 0x55 0xAA. Size byte: 0 to 127 is a
count of clusters; 128 to 255 read as signed gives record size 2^(-n) bytes (FC example: 0xF6 means 1,024). LF lists
valid bytes per sector as 256, 512, 1,024, 2,048 or 4,096. **Unverified:** whether 0xEB52 90 is required; which fields
Windows enforces; whether the OEM ID is checked.

### File record (FC `file_record.html`; LF 5.1.1, 5.2, 5.3)

0: "FILE" (or "BAAD", LF). 4: offset of update sequence array (2). 6: count of update sequence entries including the
number itself (2; LF "number of fix-up values", FC "size in words of the update sequence"). 8: $LogFile LSN (8).
16: sequence number (2). 18: hard link count (2). 20: offset of first attribute (2). 22: flags (2): 0x01 in use,
0x02 directory, 0x04 and 0x08 (named "extension" and "special index" in FC, "in $Extend" and "view index" in LF;
**the two disagree on the names**). 24: bytes in use (4). 28: bytes allocated (4). 32: base record file reference (8).
40: next attribute id (2). Later bytes (0x2A, 0x2C "record number", XP and later) are in FC only; LF says the header is
42 or 48 bytes. File reference: 6-byte record index then 2-byte sequence (FC `file_reference.html`, LF 5.3), which agrees
with FSCC. **Unverified:** the first-attribute offset on real volumes, whether a record number field is present on
current Windows, the valid range of the allocated size.

### Update sequence array (FC `fixup.html`; LF 5.4)

At the offset in the header: a 2-byte update sequence number, then one 2-byte original value per protected block. The
last 2 bytes of each 512-byte block of the record are replaced by the number when written; a reader checks the match
and restores the originals. LF notes there can be more array values than sectors. FC lists the protected records:
FILE, INDX, and `$LogFile` RCRD and RSTR. **Open:** the block size on a 4Kn volume (the text says 512-byte blocks and
"sector" interchangeably), and what a mismatch means for a record that is otherwise readable.

### Attribute header (FC `attribute_header.html`; LF 5.5.1 to 5.5.3)

Common, 16 bytes: 0 type (4), 4 length including header (4), 8 non-resident flag (1), 9 name length in characters (1),
10 name offset (2), 12 flags (2: 0x0001 compressed, 0x4000 encrypted, 0x8000 sparse; LF also names 0x00ff as the
compression mask), 14 attribute id (2). Resident (offsets from the attribute start; LF counts from +16): 16 value
length (4), 20 value offset (2), 22 indexed flag (1), 23 padding (1). Non-resident: 16 first VCN (8), 24 last VCN (8),
32 run list offset (2), 34 compression unit size (2), 36 padding (4), 40 allocated size (8), 48 real size (8),
56 initialized size (8), 64 total allocated size (8, only when the compression unit is non-zero, LF). Terminator type
0xFFFFFFFF (LF section 7 table). FC says only `$DATA` is ever compressed or sparse and only when non-resident.
**Unverified:** that the compression unit size is log2 of clusters (FC's example is 4 meaning 16 clusters); whether
the name offset must be checked against the record; the layout for an attribute with an offset-0x40 name.

### Data runs (FC `data_runs.html`; LF 5.5.5)

Each run starts with a header byte: low nibble the byte count of the length field, high nibble the byte count of the
offset field; length unsigned, offset **signed and relative to the previous run's LCN**; a header of 0x00 ends the
list; offset size 0 means a sparse run (FC). FC's worked example `21 18 34 56 00` is 0x18 clusters at LCN 0x5634.
**Unverified:** maximum field widths accepted, the sparse-run case in LF (read only through a summary), whether a first
run with a negative offset is valid, what overlapping runs mean.

### Attribute type codes (LF 6.1, table; FC for 0x10, 0x20, 0x30, 0x90, 0xA0)

0x10 `$STANDARD_INFORMATION`, 0x20 `$ATTRIBUTE_LIST`, 0x30 `$FILE_NAME`, 0x40 `$OBJECT_ID` (earlier `$VOLUME_VERSION`),
0x50 `$SECURITY_DESCRIPTOR`, 0x60 `$VOLUME_NAME`, 0x70 `$VOLUME_INFORMATION`, 0x80 `$DATA`, 0x90 `$INDEX_ROOT`,
0xA0 `$INDEX_ALLOCATION`, 0xB0 `$BITMAP`, 0xC0 `$REPARSE_POINT` (earlier `$SYMBOLIC_LINK`), 0xD0 `$EA_INFORMATION`,
0xE0 `$EA`, 0xF0 `$PROPERTY_SET`, 0x100 `$LOGGED_UTILITY_STREAM`, 0x1000 first user-defined, 0xFFFFFFFF end marker.
The names agree with FSCC 5.2; **the codes are S only**. `$TXF_DATA` is in FSCC but has no code in the pages read.

### `$FILE_NAME` (FC `file_name.html`; LF 6.4)

Resident. 0 parent file reference (8), 8 creation (8), 16 modification (8), 24 MFT change (8), 32 access (8),
40 allocated size (8), 48 real size (8), 56 flags (4), 60 extended data: reparse tag or EA size (4), 64 name length in
characters (1), 65 namespace (1), 66 name in UTF-16LE, not terminated. Namespaces (LF): 0 POSIX, 1 Windows, 2 DOS,
3 DOS and Windows. FC gives 68 to 578 bytes as the size range. **Unverified:** timestamp epoch and unit (FILETIME is
named by LF; the [MS-DTYP] definition is the anchor and is unread), surrogate handling, which namespace a reader
should prefer, case rules.

### `$ATTRIBUTE_LIST` (FC `attribute_list.html`; LF 6.3)

Entries 8-byte aligned: 0 type (4), 4 record length (2), 6 name length (1), 7 name offset (1), 8 starting VCN (8),
16 base file reference (8), 24 attribute id (2), 26 name. The list can be resident or non-resident (LF); FC says it is
sorted by type, name and sequence number, with a "not sure" about the last. **Unverified:** whether the list names
attributes in the same record, whether the file reference's sequence number must match, what a reader does with
duplicate (type, name, VCN) entries.

### Index structures (FC `index_root`, `index_allocation`, `index_record`, `index_entry`, `node_header`; LF 8.2 to 8.4)

`$INDEX_ROOT` (resident): attribute type indexed (4), collation rule (4), bytes per index record (4), clusters per
index record (FC: 1 byte then padding; LF: a 4-byte field), then a 16-byte node header, then entries. Node header:
0 offset to first entry (4), 4 total size of entries (4), 8 allocated size (4), 12 flags (FC: 1 byte, branch node;
LF: 4 bytes). `$INDEX_ALLOCATION` (non-resident): a sequence of index records, each "INDX": 4 update sequence offset
(2), 6 count (2), 8 LSN (8), 16 VCN (8), 24 node header, then the update sequence array and entries; default 4 KiB, the
size is in the root. Entry: 0 file reference (8), 8 entry length (2), 10 key length (2), 12 flags (FC 1 byte, LF 4 bytes:
1 has a sub-node, 2 is last), 16 key (the `$FILE_NAME` body for `$I30`), padded to 8, and the sub-node VCN in the last 8
bytes of the entry when flagged. Collation values (LF): 0 binary, 1 Unicode case-insensitive file name, 2 Unicode,
0x10 unsigned 32-bit, 0x11 SID, 0x12 security hash then SID, 0x13 array of 32-bit integers. **The two S documents
disagree on the width of the clusters-per-record, node flags and entry flags fields** (a one-byte field followed by
zeros reads the same as a four-byte field, so it does not change a little-endian reader, but a reader must not
treat the other bytes as meaningful). **Unverified:** the case-folding table for `$I30` (it is `$UpCase`, a file whose
layout is **unread**), whether a leaf node may hold a sub-node VCN, depth limits.

### Compression and sparse (FC `compression.html`, `data_runs.html`; LF 5.5.1, 5.5.3, 5.5.5)

A compressed stream is divided into compression units (FC: 16 clusters on NT). A unit is stored as a run that is
shorter than the unit followed by a sparse run for the remainder; a unit stored whole is stored uncompressed; a unit
that is entirely sparse is a hole. FC says each compressed block starts with a 2-byte header with a 12-bit length
and a flag 0x8000 (this is the LZNT1 chunk header of [MS-XCA] 2.5, **unread**). Sparse streams are runs with no offset.
**Unverified:** every statement here beyond the existence of the flags, in particular the unit size from the attribute
and the interaction of "initialized size" with sparse runs. The FC page has FIXMEs.

## Reading notes and conflicts to resolve

1. The two secondary documents were written years apart and sometimes name the same field differently. Conflicts are
   listed under each structure and in `ROADMAP.md` D-rows, never silently resolved.
2. Boot sector: MFT record size 1 byte (LF) versus 4 bytes (FC). Both encodings coincide on normal volumes.
3. Index root, node header and entry flag widths differ as noted; a reader that masks to the low byte is compatible with both.
4. FSCC's "always 1,024 bytes" record size versus the boot sector.
5. Fix-up stride on 4Kn volumes is not stated.

## Not found

- Any Microsoft NTFS on-disk specification. `D:\reference` has no NTFS file.
- The record numbers of the system files (only their names are normative).
- A specification test vector. There is none: every vector will be hand-built from the S layouts or taken from a real
  volume the owner supplies, and each test must say which.

## Unverified (summary)

Everything in the "secondary documents" section. Two things would raise confidence: one real NTFS volume read against
the layouts (the owner can supply one, or a Windows image made with Hyper-V `New-VHD` and formatted from a Windows
host; none was read in this session), and a deliberate read of one implementation to settle each conflict above.
Names: `ntfskit` is free per `D:\code\diskkit\PLAN.md` (checked 2026-12-04); trademarks were not checked.

## Build notes (2026-12-04): choices made while building, and one layout added

Everything below is **unverified against a real volume**. The vectors in the tests are hand-built from the layouts above
(`tests/common/mod.rs` builds a small NTFS-shaped image, derived, not real).

### `$STANDARD_INFORMATION` (FLATCAP `attributes/standard_information.html`, read in full on 2026-12-04)

Resident; minimum size 48, maximum 72 (FC). 0x00 creation time (8), 0x08 altered (8), 0x10 MFT changed (8), 0x18 read (8),
0x20 DOS file permissions (4), 0x24 maximum number of versions (4), 0x28 version number (4), 0x2C class id (4), then the
2K-era fields: 0x30 owner id (4), 0x34 security id (4), 0x38 quota charged (8), 0x40 update sequence number (8). FC notes
that a volume upgraded from v1.2 to v3.0 keeps the older, shorter length until the attribute is accessed, and asks
whether the version fields and class id are ever used. LIBFSNTFS 6.2 (verbatim part) agrees on the first two timestamps
only; the rest of its table was not read verbatim. The 48-byte and 72-byte sizes are FC alone.

### Boot sector (`boot.rs`)

Only the low byte at 64 and 68 is read (LF says one byte, FC four). Record size must be a power of two from 512 bytes to
64 KiB (the cap is the crate's). MFT and mirror cluster numbers must be non-zero and leave room for one record inside
`total_sectors`. Sectors per cluster must be a power of two from 1 to 128; bytes per sector a power of two from 256 to
4,096. The OEM id `"NTFS    "` and `0x55 0xAA` are required; the jump bytes, media descriptor and the zero-or-unused BPB
fields are ignored. `total_sectors` excludes the backup boot sector, so the source may be longer than the volume.

### Data runs (`runs.rs`)

A list that ends at a run boundary without 0x00 is accepted; a list cut inside a run is `Truncated`; bytes after 0x00 are
ignored. A field width over 8, a length width of 0 and a length of 0 are `Invalid`. The whole run (LCN + length) must lie
within the volume's cluster count. A sparse run leaves the running LCN unchanged. A negative or overflowing LCN is
`Corrupt`. Overlapping runs are not detected. At most 65,536 runs per stream (`volume::MAX_RUNS`).

### File record and fix-ups (`record.rs`, `fixup.rs`)

The fix-up block size is a caller parameter (512 by default). The count must equal `record_len / block_size + 1` exactly:
LF's "more values than sectors" is not accepted because no source says what the extras mean. The array must start at or
after offset 8, lie inside the record and not overlap a protected tail. All tails are verified before any original is
restored, and fix-ups are applied to a copy held by `FileRecord`. `FILE` is accepted, `BAAD` is `Corrupt`, anything else
`Invalid`. Bytes allocated must equal the record length and bytes in use must not exceed it. The first attribute offset
must be at least 42 (the end of the documented header), a multiple of 8 (a choice) and below bytes in use. Flags 0x04 and
0x08 are exposed as raw bits only. The 128-bit file ID form requires its high 64 bits to be zero (MS-FSCC 2.1.10, normative).

### Attributes (`attr.rs`, `filename.rs`)

A framing error (length 0, not a multiple of 8, under 16, past the region, header not fitting, no 0xFFFFFFFF marker, more
than 1,024 attributes) is yielded once and ends the walk. The name offset must be at least 24 (resident) or 64
(non-resident), the resident value offset at least 24, the run list offset in 64..=length. The compression flag is bit
0x0001 only (LIBFSNTFS's 0x00ff mask is not used). Total allocated size is read at offset 64 only when the compression
unit is non-zero and the attribute is at least 72 bytes. `allocated >= clusters * cluster_size` is checked only for the
extent with first VCN 0, equality not demanded. A `$FILE_NAME` namespace outside 0 to 3 and a zero-length name are carried,
not refused; names are UTF-16 code units, unpaired surrogates carried.

### Index structures (`index.rs`)

The full 4-byte word is read for node flags and entry flags and only the documented low bits are used (node 0x1; entry
0x1 sub-node, 0x2 last); clusters-per-record is the low byte. Node-header offsets are taken as relative to the start of
the node header (the LIBFSNTFS reading; unconfirmed); the node header sits at byte 16 of the root value and byte 24 of an
INDX record. The last entry carries no key whatever its key-length says. At most 8,192 entries per node.

### LZNT1 (`lznt1.rs`): the one normative part

[MS-XCA] 2.5 was read. 2.5.1.2: the 16-bit chunk header (0x0000 is End_of_buffer; bit 15 compressed; bits 14 to 12 the
signature, which MUST be 3; bits 11 to 0 the size minus 3 with the header counted); 2.5.1.3: flag byte read low bit first, a
set bit is a 2-byte word; 2.5.1.4: displacement and length split by M, with U the bytes already written in the current
chunk; the stored displacement is plus 1 and the stored length plus 3; 2.5.3: chunks are 4,096 bytes of output, copies
run forward byte by byte, flag bits past the chunk end are ignored; 3.3: a 59-byte vector expanding to 142 bytes, used
verbatim in `tests/lznt1.rs`. The spec states nothing about malformed input; the error mapping (`Truncated`, `Corrupt`,
`Limit`) and the zero-padding of a short unit in `decompress_unit` (NTFS policy, secondary) are the crate's. How NTFS
arranges compression units on disk remains secondary and unbuilt.

### Volume and streams (`volume.rs`)

Record 0 is found from the boot sector; its unnamed `$DATA` runs describe the MFT. A record that carries an
`$ATTRIBUTE_LIST` is `Unsupported` (extension records are not followed). Fix-ups use the 512-byte stride whatever the
sector size. A continuation extent, a compressed stream and an encrypted stream are `Unsupported`. Bytes in sparse runs
and at or past the initialized size read as zeros; a read past the real size is an error.

## Second reading round (2026-12-04): system files, `$UpCase`, volume flags, compression

Read through the same page-fetch tool as above (so each carries its caveat). LIBFSNTFS: the raw asciidoc was read verbatim
from character 0 to 119,568 of 136,962 (the last part is the GFDL appendix, summarised). FLATCAP: `files/upcase.html`,
`files/index.html`, `files/volume.html`, `concepts/collation.html`, `concepts/filename_namespace.html`.

### System file record numbers (LIBFSNTFS section 3 "The metadata files"; FLATCAP `files/index.html`; the two agree)

0 `$MFT`, 1 `$MFTMirr`, 2 `$LogFile`, 3 `$Volume`, 4 `$AttrDef`, **5 the root directory (".")**, 6 `$Bitmap`, 7 `$Boot`,
8 `$BadClus`, 9 `$Secure` (`$Quota` before NTFS 3.0), 10 `$UpCase`, 11 `$Extend`, 12 to 15 in use but empty, 16 to 23 unused;
records from 24 are ordinary files (the `$Extend` children have no fixed number in NTFS 3.x: LIBFSNTFS lists 24 to 26 and
later numbers that vary by Windows version). FLATCAP adds that the sequence number of each system file equals its record
number. MS-FSCC 5.3 (normative) gives the names but no numbers. **Secondary only; unverified.**

### `$UpCase`

LIBFSNTFS gives **no layout** (it marks `$UpCase` TODO and says only that it is the table of uppercase characters used for
case insensitivity). FLATCAP `files/upcase.html` says it is "a 128KB file full of capital letters", with an entry for each
character of the Unicode alphabet "used to compare and sort filenames", and its layout table shows `A` at offset 0x82.
Everything else is **inference, not a source statement**: 2-byte little-endian entries indexed by UTF-16 code unit
(0x82 = 2 x 0x41), 65,536 entries in 128 KiB, each entry the upper-case form. **No source says how `$I30` applies it.** Neither
document describes the collation for file names beyond "Unicode strings, case insensitive" (collation 0x01). A reader
built on this inference is marked as such and stays unconfirmed until a real volume shows that comparing with the table
reproduces the on-disk index order.

### Volume flags (LIBFSNTFS `$VOLUME_INFORMATION`, marked unverified in the source)

12 bytes: 0 unknown (8), 8 major version, 9 minor version, 10 flags (2). Flags: 0x0001 dirty, 0x0002 resize log file, 0x0004
upgrade on mount, 0x0008 mounted on NT4, 0x0010 delete USN underway, 0x0020 repair object ids, 0x4000 chkdsk underway,
0x8000 modified by chkdsk. FLATCAP's `$Volume` page does not describe the dirty flag. `$Volume` is record 3.

### Compression (LIBFSNTFS section 9 and the non-resident header; FLATCAP `compression.html`)

Typically 16 clusters form one compression unit, each unit compressed individually; the non-resident header's compression
unit size (offset 34 of the attribute, LIBFSNTFS 18 from the non-resident block) holds `n` for `2^n` clusters, and a value of 0 seen on XP is
unresolved (the source suggests 16). In the run list: data runs of fewer clusters than the unit followed by a sparse run
that pads it up to the unit mean a compressed unit; a run of the full unit length or more is stored uncompressed; a unit
that is entirely sparse is a hole. Each compressed block starts with a 2-byte header (bits 0 to 11 compressed data size,
bit 15 "data is compressed"; bits 12 to 14 unknown), which is the LZNT1 chunk header of [MS-XCA] 2.5. LIBFSNTFS says
compressed files define sparse runs without the sparse attribute flag, and lists two corruption cases (a chunk header of
0x0000; a truncated chunk) on which implementations disagreed. Windows Overlay Filter (WOF) compressed data is a different,
reparse-point based scheme and is out of scope.

### `$ATTRIBUTE_LIST` (LIBFSNTFS 6.3, re-read)

The list may be resident or non-resident; record 0 may also have one. The entry's file reference names the MFT entry that
holds (part of) the attribute; the base record reference at record offset 32 is "not set (0)" on ordinary entries. The
term "extension record" is not used by the source.

### Directory walking, attribute lists, hostile inputs (built 2026-12-04)

Each item is a choice where the sources are silent; **all unverified against a real volume**.

- `dir.rs`: an index record is read at `vcn * unit` for `index_record_size` bytes; the unit is the cluster when the record
  size is at least the cluster size, else the sector. **This rule is in neither secondary document as read** and is a
  parameter of `DirIndex::new`. Fix-ups use the 512-byte stride. The record's VCN must equal the VCN it was reached by and its
  node's allocated size must fit the record. The walk is in order (a branch entry's sub-node, then the entry; the last entry
  has no key and only a sub-node). The node branch flag is not cross-checked against the entries. A VCN reached twice is
  `Corrupt`; depth over 32 is `Limit`. The exact lookup scans the tree; the ordered descent needs a comparator matching the
  on-disk collation and can miss names otherwise. DOS-only names are not suppressed.
- `attrlist.rs`, `Volume::stream_of`: at most 1,024 entries, 64 distinct extension records, a list value of 1 MiB. Each
  extension record is read once, must be in use and name the base record's index; each entry for the wanted type and name
  must carry the sequence of the record it names and find an attribute with the same type, name and id there, and a
  non-resident entry's starting VCN must equal that attribute's first VCN. Extents are sorted by first VCN, decoded with their
  own first VCN and must be contiguous from 0; real, initialized and allocated sizes come from the extent with first VCN 0. An
  extension record's own list is ignored. The sequence of an extension record's base reference is not compared.
  `Volume::stream` and `Volume::open` still refuse a record with a list.
- Hostile inputs: `lznt1::MAX_UNIT_SIZE` = 1 MiB (a crate cap). `ntfskit-allocprobe/` is a separate crate (its own workspace)
  with a counting allocator; it is the only place `unsafe` appears.

### Review fixes (2026-12-04, after an independent read of the code)

Choices, all unverified against a real volume:

- The sub-node VCN unit of a directory index is the cluster when the index record is at least a cluster, otherwise a fixed
  512 bytes (`fixup::DEFAULT_BLOCK_SIZE`), not the volume's bytes per sector. **No recorded source says this rule.**
- A resident attribute carrying the compressed (0x0001) or sparse (0x8000) flag is accepted and its flags exposed; a
  resident value is never decompressed. FLATCAP says only non-resident `$DATA` is compressed; whether Windows writes the
  flag on a resident header (a reviewer's unconfirmed recollection) needs a real image.
- `Volume::stream` and `stream_of` refuse a record that is not in use; `stream_of` and `stream_of_ref` refuse an extension
  record (base reference index not 0); `stream_of_ref` refuses a stale sequence number.
- The hostile sweeps now also run `stream_of`, directory listing and lookup, and path resolution over bit flips and
  truncation of the directory, wide-directory, attribute-list and path images; the crafted table covers the attribute-list
  size cap (1 MiB), the extension-record cap (64) and the index-root cap (64 KiB).

## Real-volume check (2026-12-05)

**First real volume read.** One Windows Server 2025 Datacenter evaluation image (build 26100.1742, dynamic VHDX, 64 GiB
virtual, 512-byte logical sectors; a GPT disk whose largest partition is the Windows NTFS volume, 133,545,755 sectors).
The file was opened read-only through positioned reads, never mounted or written, never copied; no file name or content is
stored in the repository or printed (the tests print structure counts and one four-byte signature check). The chain is
`vhdkit` (VHDX) -> `diskkit` (GPT) -> `ntfskit` -> the first bytes of `\Windows\System32\config\SYSTEM`, which read
`regf`. The harness is `ntfskit-realimage/` (its own workspace, env-gated by `NTFSKIT_REAL_IMAGE`, needs sibling
checkouts of `vhdkit` and `diskkit`; not part of the root gates). Survey over all 112,896 MFT records. **This is one
volume, written by one Windows version, 512-byte sectors only.**

### Confirmed by the real bytes

- **Boot sector.** OEM id `NTFS    `, jump `eb 52 90`, media descriptor 0xF8, bytes per sector 512, sectors per cluster 8,
  record-size byte 0xF6 (1,024 bytes) with the three bytes after it zero, index-record-size byte 1 with three zero bytes
  after it, checksum field zero, signature `55 aa`. `total_sectors` is one less than the partition's sector count, so it
  excludes the backup boot sector (the choice recorded in "Build notes" is right). The MFT is at cluster 786,432 and the
  mirror at cluster 2.
- **The system-file record numbers** (LIBFSNTFS section 3, FLATCAP `files/index.html`): record 5 is the root directory with
  `$INDEX_ROOT`/`$INDEX_ALLOCATION`, record 3 carries `$VOLUME_NAME` and `$VOLUME_INFORMATION` (version 3.1, flags 0),
  record 9 has an `$ATTRIBUTE_LIST`-bearing index file, record 10 is `$UpCase`.
- **File record.** Update sequence array at 0x30 with count 3 on 1,024-byte records over 512-byte sectors (blocks + 1)
  and first attribute offset 0x38 on all 112,720 records that parse; the other 176 fail the `FILE` signature check (not
  examined further). Flag bits seen: 0x01, 0x02, and 0x04/0x08 on a few records (below).
- **`$MFTMirr`**: the first four records equal the mirror's (after fix-ups, update sequence array masked).
- **`$STANDARD_INFORMATION`** values are 72 bytes on 109,193 attributes and 48 bytes on 5 (the system files), matching
  FLATCAP's 48 and 72.
- **`$FILE_NAME`** namespaces 0 to 3 all occur (POSIX 42,723; Win32 84,855; DOS 84,854; Win32 and DOS 19,064).
- **Attribute list.** 3,512 `$ATTRIBUTE_LIST` attributes (3,474 resident, 38 non-resident) and 3,522 records with a
  non-zero base reference; streams assembled through lists read correctly, including the two compressed streams below.
- **Index structures.** `$INDEX_ROOT` value of the root directory: indexed type 0x30, collation 1, record size 4,096,
  clusters-per-record word `01 00 00 00`, node header at byte 16 with first-entry offset 0x10, total 0x28, allocated 0x28
  (so offsets are relative to the node header start), node flags word 1 (branch); the last entry has flags word 3
  (sub-node and last) and no key. A 4,352-entry directory (`\Windows\System32`) walks through its `$INDEX_ALLOCATION`
  records with the VCN unit equal to the cluster (record size 4,096 = cluster size), fix-ups at the 512-byte stride
  applying cleanly.
- **`$UpCase`**: record 10's `$DATA` is exactly 131,072 bytes; read as 2-byte little-endian entries indexed by UTF-16 code
  unit it maps `a` to `A`, `z` to `Z`, `é` (0xE9) to 0xC9, `α` (0x3B1) to 0x391 and leaves 0x7FFF and 0xFFFF alone. **Folding
  each unit through it and comparing unit by unit reproduces the on-disk order of the 4,352 entries of `System32`
  exactly (0 out-of-order pairs); plain binary comparison does not (723 out-of-order pairs).** So the inferred layout and
  its use for `$I30` ordering are confirmed on this directory.
- **Compression.** Two non-resident `$DATA` attributes carry the compressed flag (0x0001), both with compression-unit
  field 4 (2^4 = 16 clusters) and the total-allocated field (offset 64) present; both belong to files of 11,403,843 bytes
  reached through attribute lists, and the first 4 MiB of each decodes without error. The other 71,029 non-resident
  attributes have unit field 0. No resident attribute has the compressed or sparse flag (16,189 resident `$DATA`, all flags
  0): this neither supports nor contradicts the lenient choice.
- **Type codes** observed: 0x10, 0x20, 0x30, 0x50, 0x60, 0x70, 0x80, 0x90, 0xA0, 0xB0, 0xC0, 0xD0, 0xE0, 0x100; no 0x40
  appears.

### Conflicts between the secondary documents, and what the real volume says

- Boot record size: one byte (LIBFSNTFS) versus four (FLATCAP): **not distinguished**, the three following bytes are zero.
  Same for the index-root clusters-per-record word, the node flags and the entry flags (all zero beyond the low byte);
  the reader that masks to the low byte is correct either way.
- Flag 0x08 of the record header ("view index" versus "special index"): records 9, 24, 25 and 26 carry it, all
  non-directory index files; both names fit. Flag 0x04 ("in `$Extend`" versus "extension"): records 24 to 26, 28 and 29
  carry it, record 27 (also in the `$Extend` range) does not, so **"in `$Extend`" is not a clean reading and neither name is
  settled**; the crate keeps the neutral raw-bit names.
- Fix-up count (LIBFSNTFS "more values than sectors"): never more than blocks + 1 here.
- **Still unsettled** (not testable on this volume): the fix-up stride on 4Kn sectors; the sub-node VCN unit for an index
  record smaller than a cluster; whether Windows writes the compressed flag on a resident header; how the volume dirty
  flag looks when set (this volume is clean); `$LogFile` content; WOF.

### Whole-volume sweep (2026-12-05)

Same image, read only through `ntfskit-realimage/tests/sweep.rs` (`sweep_a_directories`, `sweep_b_streams`,
`sweep_d_paths`); counts only, nothing printed or stored.

- **Directories.** All 26,954 in-use base directory records open and list (231,494 entries; 356 empty; the largest has
  45,160 entries). Listing order is non-decreasing under `UpCase::compare` in every directory: 0 violations in 0
  directories, so the folded-order result of the first check holds across the whole volume. Every entry reference is
  inside the MFT; `lookup_fast` (ordered descent, no scan fallback) finds the first, middle and last entry of every
  directory (79,794 lookups, 0 misses, 0 wrong). Seven directories carry an `$ATTRIBUTE_LIST`; before the fix
  `Directory::open` refused them as `Unsupported` and path resolution through the biggest one failed (1,703 of 2,000 paths).
  **Fixed**: `Directory::open` is list-aware (`tests/dirlist.rs`, two tests, each shown to fail with the fix reverted).
- **Streams.** 29,755 files (every record below 64, every record with an `$ATTRIBUTE_LIST`, every third file; all 82,242
  at stride 1) read in the first and last 64 KiB with no error and no panic; 30,748 named attributes (0x100 logged utility
  streams, named `$DATA`, and the `$I30` root, allocation and bitmap) read. The one compressed stream (11,403,843 bytes,
  extents in the base and an extension record) reads identically in one call and in 4,093-byte pieces; so do 1,811
  uncompressed streams. Stream size equals the `$DATA` header's real size in every file. It equals the `$FILE_NAME` real size
  in 3,959 of 29,751 files; in all but 2 of the others (`$MFT`, `$AttrDef`) the `$FILE_NAME` copy is 0: Windows does not keep
  that copy current, so it is not a size source.
- **Records.** 176 records (16 to 23 and others) are all zero bytes and fail the `FILE` signature check: unallocated slots.
  No in-use record failed to parse.
- **Features.** 2 in-use base records have a `$REPARSE_POINT`; none has an encrypted or sparse attribute; no `Unsupported`
  was returned for any of them.
- **Paths.** 2,000 deterministic paths built from `$FILE_NAME` parents (Win32 or Win32AndDos names) resolve to the same
  record; no hard-link sibling, miss or mismatch.

### Review fixes, second round (2026-12-05)

Choices, all unverified on a real volume unless stated:

- The attribute-list extension-record cap (64) counts only the extension records named by list entries for the requested
  type and name, so a small stream is served from a file with many records for other streams; a stream that itself spans
  more than 64 extension records is `Limit`.
- Path lookup is case-insensitive, but among folded-equal non-DOS entries (POSIX names can differ only in case) an entry
  whose UTF-16 units equal the requested name exactly wins, else the first in tree order; this costs a linear scan on
  every case-different hit. Derived test only; not observed on the real volume.
- `MirrorReport::differs()` is true only when a record pair parsed and differed; a missing or too-small mirror shows only
  in `states()`. The comparison includes the LSN and slack bytes.
- Stream-name matching in `stream_of` is case-sensitive; NTFS is believed to compare names case-insensitively
  (unverified, no `$UpCase` is consulted there).
- The hostile sweeps now also cover compressed streams, reads past 4,096 bytes with extent tiling, `UpCase::load`,
  `mirror_report`, `volume_info`, and the manifest (no dependencies) and lock file are checked.

### Reparse points listed only in `$ATTRIBUTE_LIST` (2026-12-13)

`path.rs` treats a file as having a `$REPARSE_POINT` if the base record holds an attribute of type 0xC0 or its
`$ATTRIBUTE_LIST` has an entry whose type field (offset 0; LIBFSNTFS 6.3 and FLATCAP `attribute_list.html`) is 0xC0. No
extension record is read, and the entry's reference, id and sequence are not checked, so a stale entry still refuses the
path. The list is walked whole under the 1 MiB and 1,024-entry caps, and a malformed list is an error. Derived images
only; not checked on a real volume.

### Full read (2026-12-25)

Same image, `ntfskit-realimage/tests/fullread.rs` (release, 55 s; counts only, content hashed with FNV-1a and dropped,
never kept or printed). Every in-use base record's unnamed `$DATA` (82,238 streams; 4 files have none) and every named
attribute of the base records (128,118 streams) was read completely, 11,558,327,475 bytes per pass. The exception is the
one stream over 512 MiB (68,375,425,024 bytes, record 8, presumably `$BadClus`'s sparse `$Bad`), read as its first and last
MiB plus 64 evenly spaced 1 MiB windows. Two buffer shapes (1 MiB reads; alternating 4,093 and 65,537 bytes from a shifted
start) hash identically for every stream. `Stream::extents` tiles every uncompressed stream exactly (210,401 extents: in
order, no gap, no overlap, none empty, none outside the partition, equal neighbours merged), whole and over a middle
range. A third pass (extents plus direct source reads, zeros for Zero extents) matched `read_at`, but only that one stream
has a Zero extent, so sparse handling and the initialized-size boundary are barely exercised on this image. 0 errors, 0
mismatches, 0 panics. The one compressed stream has no extents by design and was read through `read_at` in both passes.
Still unconfirmed on a real volume: sparse files, uninitialized tails, encrypted attributes and cluster sizes other than
this volume's. Named streams that live only in extension records are not enumerated by the harness.

