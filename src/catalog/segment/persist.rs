//! On-disk segment image: save, memory-mapped open, and the validation
//! that rejects a corrupt or inconsistent image before it is served.

use super::*;
use crate::search::literal::Dictionary;

#[derive(Serialize, Deserialize)]
struct Image {
    root_files: Vec<(u32, u64)>,
    normalization: u32,
    roots: Vec<Root>,
    sequence: u64,
    search: LiteralImage,
    devices: ColumnImage,
    native_order: ColumnImage,
    ids: ColumnImage,
    parents: ColumnImage,
    root_ids: ColumnImage,
    names: ColumnImage,
    variants: ColumnImage,
    spellings: SpellingsImage,
    flags: ColumnImage,
    keys: ColumnImage,
    births: ColumnImage,
    sizes: ColumnImage,
    mtimes: ColumnImage,
    children: ColumnImage,
    meta_keys: Vec<String>,
    meta_postings: PostingsImage,
    tombstones: Option<Vec<u64>>,
}

impl Segment {
    pub fn save(&self, path: &Path) -> Result<()> {
        self.save_image(path, crate::catalog::normalize::VERSION)
    }
    /// Split from `save` so tests can write an image stamped with another
    /// name-normalization version.
    fn save_image(&self, path: &Path, normalization: u32) -> Result<()> {
        let mut w = Writer::create(path)?;
        let image = Image {
            root_files: self.root_files.clone(),
            normalization,
            roots: self.roots.clone(),
            sequence: self.sequence,
            search: self.search.save(&mut w)?,
            devices: self.devices.save(&mut w)?,
            native_order: self.native_order.save(&mut w)?,
            ids: self.ids.save(&mut w)?,
            parents: self.parents.save(&mut w)?,
            root_ids: self.root_ids.save(&mut w)?,
            names: self.names.save(&mut w)?,
            variants: self.variants.save(&mut w)?,
            spellings: self.spellings.save(&mut w)?,
            flags: self.flags.save(&mut w)?,
            keys: self.keys.save(&mut w)?,
            births: self.births.save(&mut w)?,
            sizes: self.sizes.save(&mut w)?,
            mtimes: self.mtimes.save(&mut w)?,
            children: self.children.save(&mut w)?,
            meta_keys: self.meta_keys.clone(),
            meta_postings: self.meta_postings.save(&mut w)?,
            tombstones: self.tombstones.clone(),
        };
        w.finish(&image)
    }
    /// # Safety
    /// Active generation files must remain immutable until all readers finish.
    pub unsafe fn open(path: &Path) -> Result<Self> {
        let reader = unsafe { Reader::open(path)? };
        let image: Image = reader.metadata()?;
        ensure!(
            image.normalization == crate::catalog::normalize::VERSION,
            "normalization mismatch"
        );
        let names = Column::load(&reader, image.names)?;
        let variants = Column::load(&reader, image.variants)?;
        let spellings = Spellings::load(&reader, image.spellings)?;
        let ids = Column::load(&reader, image.ids)?;
        let parents = Column::load(&reader, image.parents)?;
        let root_ids = Column::load(&reader, image.root_ids)?;
        let devices = Column::load(&reader, image.devices)?;
        let native_order = Column::load(&reader, image.native_order)?;
        let keys = Column::load(&reader, image.keys)?;
        let births = Column::load(&reader, image.births)?;
        let flags = Column::load(&reader, image.flags)?;
        let children = Column::load(&reader, image.children)?;
        let delta = image.tombstones.is_some();
        // Deriving the search index and checking the catalog tree and
        // identity order share nothing, so they overlap.
        let search = std::thread::scope(|scope| {
            let tree = scope.spawn(|| {
                check_tree(Tree {
                    ids: &ids,
                    parents: &parents,
                    root_ids: &root_ids,
                    flags: &flags,
                    roots: &image.roots,
                    delta,
                })
            });
            let native = scope
                .spawn(|| check_native_order(&native_order, &root_ids, &devices, &keys, &births));
            let search = (|| {
                let dictionary = LiteralIndex::load_dictionary(&reader, &image.search)?;
                let fuzzy = LiteralIndex::load_fuzzy(&reader, image.search)?;
                LiteralIndex::from_parts(
                    dictionary,
                    |dictionary| {
                        // Child order reads only names; it overlaps the rest
                        // of the derivation.
                        std::thread::scope(|inner| {
                            let children = inner.spawn(|| {
                                check_child_order(ChildOrder {
                                    children: &children,
                                    parents: &parents,
                                    names: &names,
                                    variants: &variants,
                                    spellings: &spellings,
                                    dictionary,
                                })
                            });
                            let derived = derive_search(dictionary, &names, &variants, &spellings);
                            children
                                .join()
                                .map_err(|_| anyhow::anyhow!("segment validation panicked"))??;
                            derived
                        })
                    },
                    fuzzy,
                )
            })();
            for check in [tree, native] {
                check
                    .join()
                    .map_err(|_| anyhow::anyhow!("segment validation panicked"))??;
            }
            search
        })?;
        let mut segment = Self {
            root_counts: BTreeMap::new(),
            root_files: image.root_files,
            devices,
            native_order,
            search,
            roots: image.roots,
            sequence: image.sequence,
            ids,
            parents,
            root_ids,
            names,
            variants,
            spellings,
            flags,
            keys,
            births,
            sizes: Column::load(&reader, image.sizes)?,
            mtimes: Column::load(&reader, image.mtimes)?,
            children,
            meta_keys: image.meta_keys,
            meta_postings: Postings::load(&reader, image.meta_postings)?,
            tombstones: image.tombstones,
        };
        for (root, parent) in segment.root_ids.iter().zip(segment.parents.iter()) {
            if parent != 0 {
                *segment.root_counts.entry(root).or_insert(0) += 1;
            }
        }
        // The tree, child and identity orders were checked above.
        segment.validate_with_search()?;
        // Validation touches every column. Fresh mappings let query-only
        // processes keep cold metadata pages out of their resident working set.
        segment.remap(&reader.fresh_mapping()?)?;
        // Decoded validation text must not survive as allocator cache in the
        // long-lived query process after the bounded caches have been reset.
        crate::catalog::storage::release_builder_memory();
        Ok(segment)
    }

    /// Every structural check. `open` runs the tree and identity-order
    /// checks earlier, overlapped with deriving the search index.
    #[cfg(test)]
    fn validate(&self) -> Result<()> {
        self.validate_with_search()?;
        check_tree(Tree {
            ids: &self.ids,
            parents: &self.parents,
            root_ids: &self.root_ids,
            flags: &self.flags,
            roots: &self.roots,
            delta: self.tombstones.is_some(),
        })?;
        check_child_order(ChildOrder {
            children: &self.children,
            parents: &self.parents,
            names: &self.names,
            variants: &self.variants,
            spellings: &self.spellings,
            dictionary: &self.search.dictionary(),
        })?;
        check_native_order(
            &self.native_order,
            &self.root_ids,
            &self.devices,
            &self.keys,
            &self.births,
        )
    }

    /// Checks that need the assembled segment: column lengths, ID order,
    /// name and ordinal references, roots and metadata postings.
    fn validate_with_search(&self) -> Result<()> {
        let n = self.len();
        ensure!(
            [
                self.devices.len(),
                self.native_order.len(),
                self.parents.len(),
                self.root_ids.len(),
                self.names.len(),
                self.variants.len(),
                self.flags.len(),
                self.keys.len(),
                self.births.len(),
                self.sizes.len(),
                self.mtimes.len(),
                self.children.len()
            ]
            .iter()
            .all(|&len| len == n),
            "catalog column mismatch"
        );
        ensure!(
            self.ids.pairs().all(|w| w[0] < w[1]) && self.ids.first() != Some(0),
            "invalid file IDs"
        );
        let searchable = self.search.name_count() as u32;
        ensure!(
            self.names
                .iter()
                .zip(self.variants.iter())
                .all(|(name, k)| if k == 0 {
                    name < searchable
                } else {
                    k <= self.spellings.count(name)
                })
                && self
                    .children
                    .iter()
                    .chain(self.native_order.iter())
                    .all(|i| (i as usize) < n),
            "invalid catalog references"
        );
        ensure!(
            self.tombstones
                .as_ref()
                .is_none_or(|t| t.first() != Some(&0) && t.windows(2).all(|w| w[0] < w[1])),
            "invalid tombstones"
        );
        // The independent whole-catalog passes run on their own threads:
        // together they are most of a large segment's load time.
        self.validate_references()
    }

    /// Roots, parent links, metadata and search ordinals, and root lookup.
    fn validate_references(&self) -> Result<()> {
        let n = self.len();
        let mut root_ids = std::collections::HashSet::new();
        ensure!(
            self.roots
                .iter()
                .all(|root| root.id != 0 && root_ids.insert(root.id)),
            "duplicate or zero root ID"
        );
        ensure!(
            self.meta_keys.len() == self.meta_postings.len()
                && self.meta_keys.windows(2).all(|w| w[0] < w[1]),
            "invalid metadata keys"
        );
        for i in 0..self.meta_postings.len() {
            ensure!(
                self.meta_postings.get(i as u32).all(|v| (v as usize) < n),
                "invalid metadata ordinal"
            );
        }
        // Search postings need no check: `open` derives them from `names`.
        ensure!(
            self.root_files
                .iter()
                .all(|(r, id)| self
                    .slot(*id)
                    .is_some_and(|i| self.parents.get(i) == 0 && self.root_ids.get(i) == *r)),
            "invalid root records"
        );
        let mut root_files = std::collections::HashSet::new();
        ensure!(
            self.root_files.len() == self.parents.iter().filter(|&parent| parent == 0).count()
                && self
                    .root_files
                    .iter()
                    .all(|&(root, _)| root_files.insert(root)),
            "incomplete or duplicate root lookup"
        );
        Ok(())
    }

    fn remap(&mut self, reader: &Reader) -> Result<()> {
        self.ids.remap(reader)?;
        self.parents.remap(reader)?;
        self.root_ids.remap(reader)?;
        self.names.remap(reader)?;
        self.variants.remap(reader)?;
        self.devices.remap(reader)?;
        self.native_order.remap(reader)?;
        self.flags.remap(reader)?;
        self.keys.remap(reader)?;
        self.births.remap(reader)?;
        self.sizes.remap(reader)?;
        self.mtimes.remap(reader)?;
        self.children.remap(reader)?;
        self.meta_postings.remap(reader)?;
        self.search.remap(reader)?;
        Ok(())
    }
}

/// The columns `check_tree` reads, before a segment is assembled.
struct Tree<'a> {
    ids: &'a Column<u64>,
    parents: &'a Column<u64>,
    root_ids: &'a Column<u32>,
    flags: &'a Column<u32>,
    roots: &'a [super::Root],
    delta: bool,
}

/// Every record belongs to a known root and its parent chain reaches a
/// root directory (or, in a delta, an older level) through directories,
/// without a cycle or crossing roots. Each record is visited once, so each
/// parent link is resolved once. Parent IDs resolve to slots through `ids`,
/// which the caller checks are increasing: a lookup in an unsorted column
/// can only miss, which fails here as well.
fn check_tree(tree: Tree<'_>) -> Result<()> {
    let Tree {
        ids,
        parents,
        root_ids,
        flags,
        roots,
        delta,
    } = tree;
    let n = ids.len();
    ensure!(
        parents.len() == n && root_ids.len() == n && flags.len() == n,
        "catalog column mismatch"
    );
    let directory = |slot: usize| flags.get(slot) as u8 & Record::DIRECTORY != 0;
    let mut chain = Vec::new();
    let mut color = vec![0u8; n];
    for start in 0..n {
        chain.clear();
        let mut at = start;
        while color[at] == 0 {
            color[at] = 1;
            chain.push(at);
            let root = root_ids.get(at);
            ensure!(roots.iter().any(|r| r.id == root), "unknown root");
            if parents.get(at) == 0 {
                ensure!(directory(at), "root record is not a directory");
                break;
            }
            // A delta's chain may continue in an older level.
            let Some(parent) = ids.position_strict(parents.get(at)) else {
                ensure!(delta, "missing parent");
                break;
            };
            ensure!(directory(parent), "missing parent");
            ensure!(root_ids.get(parent) == root, "parent crosses roots");
            at = parent;
            ensure!(color[at] != 1, "parent cycle");
        }
        for &i in &chain {
            color[i] = 2;
        }
    }
    Ok(())
}

/// Bounds alone are insufficient: duplicate or unsorted ordinals make
/// binary child/native lookups silently miss valid records.
fn check_permutation(what: &str, ordinals: &Column<u32>) -> Result<()> {
    let mut seen = vec![false; ordinals.len()];
    for ordinal in ordinals.iter() {
        ensure!(
            (ordinal as usize) < seen.len()
                && !std::mem::replace(&mut seen[ordinal as usize], true),
            "duplicate {what} ordinal"
        );
    }
    Ok(())
}

/// The columns `check_child_order` reads, before a segment is assembled.
struct ChildOrder<'a> {
    children: &'a Column<u32>,
    parents: &'a Column<u64>,
    names: &'a Column<u32>,
    variants: &'a Column<u32>,
    spellings: &'a Spellings,
    dictionary: &'a Dictionary,
}

/// The child lookup is a permutation sorted by (parent, native name).
/// Names only need comparing between siblings, and two names spelled as
/// their folded text compare by dictionary byte order. It may run before
/// the name references are validated, so unresolvable names fail here
/// rather than panic.
fn check_child_order(order: ChildOrder<'_>) -> Result<()> {
    let ChildOrder {
        children,
        parents,
        names,
        variants,
        spellings,
        dictionary,
    } = order;
    let n = parents.len();
    ensure!(
        [children.len(), names.len(), variants.len()]
            .iter()
            .all(|&len| len == n),
        "catalog column mismatch"
    );
    check_permutation("child", children)?;
    let count = dictionary.len();
    let mut lexical = vec![0u32; count];
    for (position, &id) in dictionary.sorted.iter().enumerate() {
        lexical[id as usize] = position as u32;
    }
    let raw = |slot: usize| -> Result<std::borrow::Cow<'_, [u8]>> {
        let (name, k) = (names.get(slot), variants.get(slot));
        let folded = ((name as usize) < count).then(|| dictionary.name(name).as_bytes());
        let spelled = if k == 0 {
            folded.map(std::borrow::Cow::Borrowed)
        } else {
            spellings.try_spelling(name, k, folded)
        };
        spelled.ok_or_else(|| anyhow::anyhow!("invalid catalog references"))
    };
    for pair in children.pairs() {
        let (left, right) = (pair[0] as usize, pair[1] as usize);
        let ordered = match parents.get(left).cmp(&parents.get(right)) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Greater => false,
            std::cmp::Ordering::Equal => {
                let (a, b) = (names.get(left) as usize, names.get(right) as usize);
                if variants.get(left) == 0 && variants.get(right) == 0 && a < count && b < count {
                    lexical[a] <= lexical[b]
                } else {
                    raw(left)? <= raw(right)?
                }
            }
        };
        ensure!(ordered, "unsorted child lookup");
    }
    Ok(())
}

/// The identity lookup is a permutation sorted by (root, device, key, birth).
fn check_native_order(
    native_order: &Column<u32>,
    root_ids: &Column<u32>,
    devices: &Column<u64>,
    keys: &Column<u64>,
    births: &Column<u64>,
) -> Result<()> {
    let n = native_order.len();
    ensure!(
        [root_ids.len(), devices.len(), keys.len(), births.len()]
            .iter()
            .all(|&len| len == n),
        "catalog column mismatch"
    );
    check_permutation("native", native_order)?;
    let native_key = |slot: usize| {
        (
            root_ids.get(slot),
            devices.get(slot),
            keys.get(slot),
            births.get(slot),
        )
    };
    ensure!(
        native_order
            .pairs()
            .all(|pair| native_key(pair[0] as usize) <= native_key(pair[1] as usize)),
        "unsorted native lookup"
    );
    Ok(())
}

/// Name postings and boundary positions, derived from the catalog's name
/// column and the stored spellings rather than read from disk. Every
/// reference is validated here, before the index is assembled.
fn derive_search(
    dictionary: &Dictionary,
    names: &Column<u32>,
    variants: &Column<u32>,
    spellings: &Spellings,
) -> Result<(Postings, Vec<u32>)> {
    let count = dictionary.len();
    ensure!(names.len() == variants.len(), "catalog column mismatch");
    // Postings: a counting sort by name keeps each list in slot order.
    let mut starts = vec![0u32; count + 1];
    let mut identity = vec![false; count];
    for (name, k) in names.iter().zip(variants.iter()) {
        if (name as usize) < count {
            starts[name as usize + 1] += 1;
            identity[name as usize] |= k == 0;
        }
        ensure!(
            if k == 0 {
                (name as usize) < count
            } else {
                k <= spellings.count(name)
            },
            "invalid catalog references"
        );
    }
    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }
    // The postings inversion and the boundary union are independent.
    let (postings, boundaries) = std::thread::scope(|scope| {
        let postings = scope.spawn(|| {
            let mut flat = vec![0u32; starts[count] as usize];
            let mut next = starts.clone();
            for (slot, name) in names.iter().enumerate() {
                if (name as usize) < count {
                    flat[next[name as usize] as usize] = slot as u32;
                    next[name as usize] += 1;
                }
            }
            drop(next);
            Postings::build(
                starts
                    .windows(2)
                    .map(|w| &flat[w[0] as usize..w[1] as usize]),
            )
        });
        let boundaries = spelled_boundaries(dictionary, spellings, &identity);
        let postings = postings
            .join()
            .map_err(|_| anyhow::anyhow!("postings derivation panicked"))?;
        anyhow::Ok((postings?, boundaries?))
    })?;
    for &name in spellings.names() {
        if name as usize >= count {
            spellings.validate(name, None)?;
        }
    }
    Ok((postings, boundaries))
}

/// Boundary positions in dictionary text: for each name, the union over
/// the folded text (if some entry uses it verbatim) and every stored
/// spelling, each checked against the folded text first.
fn spelled_boundaries(
    dictionary: &Dictionary,
    spellings: &Spellings,
    identity: &[bool],
) -> Result<Vec<u32>> {
    let mut boundaries = Vec::new();
    let mut local = Vec::new();
    for name in 0..dictionary.len() as u32 {
        let folded = dictionary.name(name);
        spellings.validate(name, Some(folded))?;
        local.clear();
        if identity[name as usize] {
            crate::search::literal::folded_boundaries(folded, &mut local);
        }
        for k in 1..=spellings.count(name) {
            let raw = spellings.spelling(name, k, Some(folded.as_bytes()));
            // Validation guarantees spellings of searchable names are UTF-8.
            let raw = std::str::from_utf8(&raw)?;
            crate::search::literal::folded_boundaries(raw, &mut local);
        }
        local.sort_unstable();
        let offset = dictionary.offsets[name as usize] as usize;
        boundaries.extend(
            local
                .iter()
                .filter(|&&p| p < folded.len())
                .map(|&p| (offset + p) as u32),
        );
    }
    Ok(boundaries)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two roots: `/a/sub/deep/f` (IDs 1-4) and `/b/g` (IDs 5-6); slot = ID - 1.
    fn fixture() -> Segment {
        let record = |id: u64, parent: u64, root: u32, name: &str, dir: bool| Record {
            id,
            parent,
            root,
            name: name.as_bytes().to_vec(),
            flags: u8::from(dir),
            identity: Identity {
                device: 1,
                key: id,
                birth: 1,
            },
            size: Some(id),
            mtime: Some(1_700_000_000),
        };
        let records = [
            record(1, 0, 1, "a", true),
            record(2, 1, 1, "sub", true),
            record(3, 2, 1, "deep", true),
            record(4, 3, 1, "f", false),
            record(5, 0, 2, "b", true),
            record(6, 5, 2, "g", false),
        ];
        let roots = [(1, "/a"), (2, "/b")]
            .map(|(id, path)| Root {
                id,
                path: path.into(),
                device: 1,
            })
            .to_vec();
        Segment::build(records, roots, 9).unwrap()
    }

    fn with_parent(segment: &mut Segment, slot: usize, parent: u64) {
        let mut parents: Vec<u64> = segment.parents.iter().collect();
        parents[slot] = parent;
        segment.parents = parents.into();
    }

    fn assert_rejects(segment: &Segment, message: &str) {
        let error = format!("{:#}", segment.validate().unwrap_err());
        assert!(
            error.contains(message),
            "expected {message:?}, got {error:?}"
        );
    }

    #[test]
    fn accepts_fixture() {
        fixture().validate().unwrap();
    }

    #[test]
    fn rejects_column_length_mismatch() {
        let mut segment = fixture();
        segment.births = vec![1u64; 5].into();
        assert_rejects(&segment, "catalog column mismatch");
    }

    #[test]
    fn rejects_unsorted_or_zero_file_ids() {
        let mut segment = fixture();
        segment.ids = vec![1u64, 2, 2, 4, 5, 6].into();
        assert_rejects(&segment, "invalid file IDs");
        let mut segment = fixture();
        segment.ids = vec![0u64, 2, 3, 4, 5, 6].into();
        assert_rejects(&segment, "invalid file IDs");
    }

    #[test]
    fn rejects_spelling_references_that_do_not_exist() {
        // Variant 3 of a name with no stored spellings.
        let mut segment = fixture();
        let mut variants: Vec<u32> = segment.variants.iter().collect();
        variants[2] = 3;
        segment.variants = variants.into();
        assert_rejects(&segment, "invalid catalog references");
        // A searchable spelling (variant 0) of a name past the dictionary.
        let mut segment = fixture();
        let mut names: Vec<u32> = segment.names.iter().collect();
        names[2] = segment.search.name_count() as u32 + 7;
        segment.names = names.into();
        let mut variants: Vec<u32> = segment.variants.iter().collect();
        variants[2] = 0;
        segment.variants = variants.into();
        assert_rejects(&segment, "invalid catalog references");
    }

    /// `open` checks child order on another thread before the name
    /// references are validated; a bad reference between siblings (the two
    /// roots) must fail cleanly there, not panic.
    #[test]
    fn open_rejects_bad_sibling_spellings_without_panicking() {
        for (variant, name_past_dictionary) in [(3, false), (0, true), (1, true)] {
            let mut segment = fixture();
            for slot in [0, 4] {
                assert_eq!(segment.parents.get(slot), 0, "slots 0 and 4 are the roots");
            }
            let mut variants: Vec<u32> = segment.variants.iter().collect();
            variants[0] = variant;
            segment.variants = variants.into();
            if name_past_dictionary {
                let mut names: Vec<u32> = segment.names.iter().collect();
                names[0] = segment.search.name_count() as u32 + 7;
                segment.names = names.into();
            }
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("segment.fx2");
            segment.save(&path).unwrap();
            let error = format!("{:#}", unsafe { Segment::open(&path) }.err().unwrap());
            assert!(
                error.contains("invalid catalog references"),
                "variant {variant}: {error}"
            );
        }
    }

    #[test]
    fn rejects_out_of_range_references() {
        let mut segment = fixture();
        segment.names = vec![0u32, 1, 2, 3, 4, 99].into();
        assert_rejects(&segment, "invalid catalog references");
        let mut segment = fixture();
        segment.children = vec![0u32, 4, 1, 2, 3, 6].into();
        assert_rejects(&segment, "invalid catalog references");
        let mut segment = fixture();
        segment.native_order = vec![0u32, 1, 2, 3, 4, 6].into();
        assert_rejects(&segment, "invalid catalog references");
    }

    #[test]
    fn rejects_zero_or_unsorted_tombstones() {
        let mut segment = fixture();
        segment.tombstones = Some(vec![0, 7]);
        assert_rejects(&segment, "invalid tombstones");
        let mut segment = fixture();
        segment.tombstones = Some(vec![8, 7]);
        assert_rejects(&segment, "invalid tombstones");
    }

    #[test]
    fn rejects_duplicate_or_zero_root_ids() {
        let mut segment = fixture();
        let duplicate = segment.roots[0].clone();
        segment.roots.push(duplicate);
        assert_rejects(&segment, "duplicate or zero root ID");
        let mut segment = fixture();
        segment.roots[0].id = 0;
        assert_rejects(&segment, "duplicate or zero root ID");
    }

    #[test]
    fn rejects_record_under_unknown_root() {
        let mut segment = fixture();
        segment.roots.pop();
        assert_rejects(&segment, "unknown root");
    }

    #[test]
    fn rejects_root_record_that_is_not_a_directory() {
        let mut segment = fixture();
        let mut flags: Vec<u32> = segment.flags.iter().collect();
        flags[4] &= !u32::from(Record::DIRECTORY);
        segment.flags = flags.into();
        assert_rejects(&segment, "root record is not a directory");
    }

    #[test]
    fn rejects_missing_parent_unless_delta() {
        let mut segment = fixture();
        with_parent(&mut segment, 5, 99);
        assert_rejects(&segment, "missing parent");
        // A delta's parent may live in an older level.
        segment.tombstones = Some(Vec::new());
        segment.validate().unwrap();
    }

    #[test]
    fn rejects_parent_that_is_a_file() {
        let mut segment = fixture();
        with_parent(&mut segment, 5, 4);
        assert_rejects(&segment, "missing parent");
    }

    #[test]
    fn rejects_parent_in_another_root() {
        let mut segment = fixture();
        with_parent(&mut segment, 5, 3);
        assert_rejects(&segment, "parent crosses roots");
    }

    #[test]
    fn rejects_parent_cycles() {
        let mut segment = fixture();
        with_parent(&mut segment, 1, 2);
        assert_rejects(&segment, "parent cycle");
        let mut segment = fixture();
        // sub -> deep -> sub
        with_parent(&mut segment, 1, 3);
        assert_rejects(&segment, "parent cycle");
    }

    #[test]
    fn rejects_invalid_metadata_keys() {
        let mut segment = fixture();
        segment.meta_keys.push("~extra".into());
        assert_rejects(&segment, "invalid metadata keys");
    }

    #[test]
    fn rejects_root_lookup_to_non_root_record() {
        let mut segment = fixture();
        segment.root_files[0] = (1, 2);
        assert_rejects(&segment, "invalid root records");
        let mut segment = fixture();
        segment.root_files[0] = (2, 1);
        assert_rejects(&segment, "invalid root records");
    }

    #[test]
    fn rejects_incomplete_or_duplicate_root_lookup() {
        let mut segment = fixture();
        segment.root_files.pop();
        assert_rejects(&segment, "incomplete or duplicate root lookup");
        let mut segment = fixture();
        segment.root_files = vec![(1, 1), (1, 1)];
        assert_rejects(&segment, "incomplete or duplicate root lookup");
    }

    #[test]
    fn rejects_duplicate_lookup_ordinals() {
        let mut segment = fixture();
        let mut children: Vec<u32> = segment.children.iter().collect();
        children[1] = children[0];
        segment.children = children.into();
        assert_rejects(&segment, "duplicate child ordinal");
        let mut segment = fixture();
        segment.native_order = vec![0u32, 0, 2, 3, 4, 5].into();
        assert_rejects(&segment, "duplicate native ordinal");
    }

    #[test]
    fn rejects_unsorted_lookups() {
        let mut segment = fixture();
        let mut children: Vec<u32> = segment.children.iter().collect();
        children.reverse();
        segment.children = children.into();
        assert_rejects(&segment, "unsorted child lookup");
        let mut segment = fixture();
        segment.native_order = vec![1u32, 0, 2, 3, 4, 5].into();
        assert_rejects(&segment, "unsorted native lookup");
    }

    #[test]
    fn open_roundtrip_preserves_root_counts() {
        let segment = fixture();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("segment.fx2");
        segment.save(&path).unwrap();
        let reopened = unsafe { Segment::open(&path) }.unwrap();
        assert_eq!(reopened.sequence, 9);
        assert_eq!(reopened.root_files, segment.root_files);
        for root in [1, 2, 3] {
            assert_eq!(reopened.root_count(root), segment.root_count(root));
        }
        assert_eq!((reopened.root_count(1), reopened.root_count(2)), (3, 1));
    }

    #[test]
    fn open_rejects_other_normalization_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("segment.fx2");
        let version = crate::catalog::normalize::VERSION.wrapping_add(1);
        fixture().save_image(&path, version).unwrap();
        let error = unsafe { Segment::open(&path) }.err().unwrap();
        assert!(format!("{error:#}").contains("normalization mismatch"));
    }
}
