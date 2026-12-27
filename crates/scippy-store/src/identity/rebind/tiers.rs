//! The pool of old entities and new items, and the tiers that pair them.
//!
//! A tier pairs by an address or a name, or by content. A pair by a name alone can join two things
//! that have nothing else in common: every program has a `main`, and every note a `TODO`. So a pair
//! binds only when the content does not speak against it. Else the old entity goes to review, with
//! the item as its candidate.

use super::input::{Input, Item};
use super::*;
use crate::identity::{BindOutcome, Locator, OutcomeRow, Tier};
use scippy_model::sha256_hex;

// ---- The pool ----

/// One old entity with the data that the tiers read.
pub(super) struct Old {
    pub id: String,
    pub kind: EntityKind,
    pub parent_id: Option<String>,
    pub cur: Locator,
    /// The locators from seq 1 up, for tier T1h.
    pub older: Vec<Older>,
    pub outcome: Option<OutcomeRow>,
}

/// An address that an entity had before.
pub(super) struct Older {
    pub key: String,
    pub body_digest: Option<String>,
}

impl Old {
    fn older_keys(&self) -> Vec<String> {
        self.older.iter().map(|l| l.key.clone()).collect()
    }

    pub fn is_child(&self) -> bool {
        self.parent_id.is_some()
    }

    /// The last run found no declaration for the entity. A declaration at its address is a new one.
    fn lost(&self) -> bool {
        let outcome = self.outcome.as_ref().map(|row| row.outcome);
        matches!(
            outcome,
            Some(BindOutcome::Ambiguous | BindOutcome::Orphaned)
        )
    }
}

/// The result of one tier: the one-to-one pairs, and the candidates of each old entity that
/// has candidates but no pair.
type Found = (Vec<(usize, usize)>, Vec<(usize, Vec<usize>)>);

/// How a tier pairs old entities with items.
struct Spec<'f> {
    tier: Tier,
    /// The keys of an old entity. The empty list means: the tier skips it.
    old_keys: &'f dyn Fn(&Old) -> Vec<String>,
    /// The key of an item. `None` means: the tier skips it.
    new_key: &'f dyn Fn(&Item) -> Option<String>,
    /// A last test on a pair.
    accept: &'f dyn Fn(&Old, &Item) -> bool,
    /// The pair binds. Else the item is a candidate for review.
    sure: &'f dyn Fn(&Old, &Item) -> bool,
    /// Several candidates: keep those with an equal signature digest, then an equal body digest.
    narrow: bool,
}

/// The state of one rebinding: the old entities, the new items, and the pairs so far.
pub(super) struct Pool<'a> {
    pub input: &'a Input,
    /// The items of the input. The note family fills the keys of the children, and sets
    /// `parent_key` to the entity id of the parent.
    pub items: Vec<Item>,
    /// The tiers read the children, not the parents.
    pub children: bool,
    /// An old entity or an item that a group rule settled. Later tiers skip it.
    pub old_frozen: Vec<bool>,
    pub new_frozen: Vec<bool>,
    pub olds: Vec<Old>,
    /// For each old entity, the item that it bound to, and the tier.
    pub old_bound: Vec<Option<(usize, Tier)>>,
    /// For each item, the old entity that it bound to.
    pub new_bound: Vec<Option<usize>>,
    /// For each old entity, the tier that first left it candidates, and the items.
    pub hints: Vec<Option<(Tier, BTreeSet<usize>)>>,
    pub vetoes: HashMap<String, HashSet<String>>,
    pub min_tokens: i64,
}

/// True when both digests of the signature exist and are equal.
fn same_sig(o: &Old, i: &Item) -> bool {
    o.cur.sig_digest.is_some() && o.cur.sig_digest == i.sig_digest
}

/// True when both digests of the body exist and are equal, and the body has `min` tokens or
/// more. A short body, such as `pass`, is equal in many places.
fn same_body(min: i64, o: &Old, i: &Item) -> bool {
    o.cur.body_digest.is_some()
        && o.cur.body_digest == i.body_digest
        && i.body_tokens.is_some_and(|t| t >= min)
}

/// The content does not speak against the pair: it is equal, or the item has no digest. An entity can
/// lack the digest that its item has, because its pack gave none then. Nobody can compare them then.
fn agrees(o: &Old, i: &Item) -> bool {
    i.body_digest.is_none() || o.cur.body_digest == i.body_digest
}

fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The content of a declaration that left its address: the kind and the digest.
type Content = (&'static str, String);

fn content(kind: EntityKind, digest: &Option<String>) -> Option<Content> {
    let digest = digest.clone().filter(|d| !blank(Some(d)))?;
    Some((kind.as_str(), digest))
}

/// The ordinals and the digests of the sections of some headings.
type Sections = Vec<(u32, Option<String>)>;

/// The item is at an address that the entity had before, with the content that it had there or has
/// now. Other content at an old address can be another declaration that got the name.
fn returns(o: &Old, i: &Item) -> bool {
    let known = o.older.iter().filter(|l| l.key == i.key);
    agrees(o, i) || known.into_iter().any(|l| l.body_digest == i.body_digest)
}

/// The digest of a file with no content. Such files are equal and have nothing in common.
fn blank(digest: Option<&str>) -> bool {
    static BLANK: std::sync::LazyLock<[String; 3]> =
        std::sync::LazyLock::new(|| ["", "\n", "\r\n"].map(|t| sha256_hex(t.as_bytes())));
    digest.is_some_and(|d| BLANK.iter().any(|b| b == d))
}

/// T3 accepts a pair in another path that has an equal container or an equal body.
fn t3_accept(min: i64, o: &Old, i: &Item) -> bool {
    // A class signature is only its name and bases, so two top-level classes need an equal body.
    let top_class = o.kind == EntityKind::Class && o.cur.container.is_empty();
    let same_place = o.cur.container == i.container && !top_class;
    o.cur.path != i.path && (same_place || same_body(min, o, i))
}

impl<'a> Pool<'a> {
    pub fn item(&self, n: usize) -> &Item {
        &self.items[n]
    }

    fn vetoed(&self, old: &Old, item: &Item) -> bool {
        self.vetoes
            .get(&old.id)
            .is_some_and(|keys| keys.contains(&item.key))
    }

    /// Keep the items with an equal signature digest, then those with an equal body digest.
    /// A step that would keep none changes nothing.
    fn narrow(&self, mut found: Vec<usize>, sig: Option<&str>, body: Option<&str>) -> Vec<usize> {
        if found.len() > 1 {
            let same: Vec<usize> = found
                .iter()
                .copied()
                .filter(|&n| sig.is_some() && self.item(n).sig_digest.as_deref() == sig)
                .collect();
            if !same.is_empty() {
                found = same;
            }
        }
        if found.len() > 1 {
            let same: Vec<usize> = found
                .iter()
                .copied()
                .filter(|&n| body.is_some() && self.item(n).body_digest.as_deref() == body)
                .collect();
            if !same.is_empty() {
                found = same;
            }
        }
        found
    }

    fn bind(&mut self, o: usize, n: usize, tier: Tier) {
        self.old_bound[o] = Some((n, tier));
        self.new_bound[n] = Some(o);
    }

    /// Find the pairs of one tier without applying them. The result holds the one-to-one pairs
    /// and, for each old entity that has candidates but no pair, its candidates.
    fn find(&self, spec: &Spec<'_>) -> Found {
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (n, item) in self.items.iter().enumerate() {
            if item.is_child() != self.children || self.new_bound[n].is_some() || self.new_frozen[n]
            {
                continue;
            }
            if let Some(key) = (spec.new_key)(item) {
                groups.entry(key).or_default().push(n);
            }
        }
        // The candidates of each unbound old entity.
        let mut candidates: Vec<(usize, Vec<usize>)> = Vec::new();
        for (o, old) in self.olds.iter().enumerate() {
            if old.is_child() != self.children || self.old_bound[o].is_some() || self.old_frozen[o]
            {
                continue;
            }
            let mut found: Vec<usize> = Vec::new();
            for key in (spec.old_keys)(old) {
                if let Some(group) = groups.get(&key) {
                    found.extend(group.iter().copied());
                }
            }
            found.sort_unstable();
            found.dedup();
            found.retain(|&n| {
                let item = self.item(n);
                (spec.accept)(old, item) && !self.vetoed(old, item)
            });
            if found.is_empty() {
                continue;
            }
            if spec.narrow {
                found = self.narrow(
                    found,
                    old.cur.sig_digest.as_deref(),
                    old.cur.body_digest.as_deref(),
                );
            }
            candidates.push((o, found));
        }
        // The claimants of each item.
        let mut claimants: HashMap<usize, Vec<usize>> = HashMap::new();
        for (o, found) in &candidates {
            for &n in found {
                claimants.entry(n).or_default().push(*o);
            }
        }
        if spec.narrow {
            for (&n, claim) in claimants.iter_mut() {
                if claim.len() < 2 {
                    continue;
                }
                let item = self.item(n);
                let mut kept = claim.clone();
                if item.sig_digest.is_some() {
                    let same: Vec<usize> = kept
                        .iter()
                        .copied()
                        .filter(|&o| self.olds[o].cur.sig_digest == item.sig_digest)
                        .collect();
                    if !same.is_empty() {
                        kept = same;
                    }
                }
                if kept.len() > 1 && item.body_digest.is_some() {
                    let same: Vec<usize> = kept
                        .iter()
                        .copied()
                        .filter(|&o| self.olds[o].cur.body_digest == item.body_digest)
                        .collect();
                    if !same.is_empty() {
                        kept = same;
                    }
                }
                *claim = kept;
            }
        }
        let mut pairs = Vec::new();
        let mut left = Vec::new();
        for (o, found) in candidates {
            if found.len() == 1 && claimants[&found[0]] == [o] {
                pairs.push((o, found[0]));
            } else {
                left.push((o, found));
            }
        }
        (pairs, left)
    }

    /// Run one tier: bind the pairs, and note the candidates of the rest.
    fn run(&mut self, spec: &Spec<'_>) {
        let (pairs, left) = self.find(spec);
        let (sure, unsure): (Vec<_>, Vec<_>) = pairs
            .into_iter()
            .partition(|&(o, n)| (spec.sure)(&self.olds[o], self.item(n)));
        for (o, n) in sure {
            self.bind(o, n, spec.tier);
        }
        let unsure = unsure.into_iter().map(|(o, n)| (o, vec![n]));
        for (o, found) in left.into_iter().chain(unsure) {
            let hint = self.hints[o].get_or_insert((spec.tier, BTreeSet::new()));
            hint.1.extend(found);
        }
    }

    /// The contents that are no longer at the address where the last run found them, with the files
    /// that held them.
    fn displaced(&self) -> HashMap<Content, HashSet<String>> {
        let there: HashMap<&str, &Item> = self.items.iter().map(|i| (i.key.as_str(), i)).collect();
        let mut out: HashMap<Content, HashSet<String>> = HashMap::new();
        for o in &self.olds {
            let short = o.cur.body_tokens.is_some_and(|t| t < self.min_tokens);
            let stays = there.get(o.cur.key.as_str()).is_some_and(|i| agrees(o, i));
            let counts = o.is_child() == self.children && !o.lost() && !short && !stays;
            if let Some(content) = content(o.kind, &o.cur.body_digest).filter(|_| counts) {
                out.entry(content).or_default().insert(o.cur.path.clone());
            }
        }
        out
    }

    /// Whether the content at the address of an old entity is the one that another declaration had:
    /// the two changed places, or one took the name of the other. An edit in place is not that.
    fn foreign(&self) -> impl Fn(&Old, &Item) -> bool + use<> {
        let displaced = self.displaced();
        let present: HashSet<Content> = self
            .items
            .iter()
            .filter_map(|i| content(i.kind, &i.body_digest))
            .collect();
        move |o, i| {
            let from = content(i.kind, &i.body_digest).and_then(|c| displaced.get(&c));
            let own = content(o.kind, &o.cur.body_digest);
            // An edit can make a declaration equal to one of another file that goes. A whole note
            // does not become another one by an edit.
            let certain = |from: &HashSet<String>| {
                i.kind == EntityKind::Note
                    || from.contains(&i.path)
                    || own.as_ref().is_some_and(|c| present.contains(c))
            };
            o.cur.body_digest != i.body_digest && from.is_some_and(certain)
        }
    }

    /// Whether another old entity stands in the folder of the item, with its name, kind, container
    /// and content, and the entity that returns does not. The item is then that one, and an address
    /// that an entity had before does not take it: copies of a module can pass one address among
    /// them.
    fn claimed(&self) -> impl Fn(&Old, &Item) -> bool + use<> {
        type Place = (String, String, String, &'static str);
        let mut at: HashMap<Place, Vec<(String, Option<String>)>> = HashMap::new();
        for (o, old) in self.olds.iter().enumerate() {
            if old.is_child() != self.children || self.old_bound[o].is_some() {
                continue;
            }
            let cur = &old.cur;
            let place = (
                dir_of(&cur.path).to_owned(),
                cur.container.clone(),
                cur.name.clone(),
                old.kind.as_str(),
            );
            let here = (old.id.clone(), cur.body_digest.clone());
            at.entry(place).or_default().push(here);
        }
        move |o, i| {
            let place = (
                dir_of(&i.path).to_owned(),
                i.container.clone(),
                i.name.clone(),
                i.kind.as_str(),
            );
            let there = at.get(&place).into_iter().flatten();
            let own = |(id, digest): &(String, Option<String>)| {
                *id != o.id && (i.body_digest.is_none() || *digest == i.body_digest)
            };
            dir_of(&o.cur.path) != dir_of(&i.path) && there.into_iter().any(own)
        }
    }

    /// The old entities whose content is now at a new place, while other content is at their address.
    /// It can be a rename with a new declaration of the old name, or a copy with an edit of the
    /// original. Nobody can tell, so both places are candidates for review. The values are the items.
    ///
    /// A short content is equal in many places, so it counts only when two entities exchanged their
    /// contents. A note stays at its path. A heading or a block counts in its own note. Only the
    /// module of a unit has a content, its unit name: it also counts when the file of the module
    /// takes another name and a module of the folder keeps the old one, as when one file leaves its
    /// unit.
    fn split(&self) -> HashMap<usize, BTreeSet<usize>> {
        let mut at: HashMap<&str, usize> = HashMap::new();
        for (n, item) in self.items.iter().enumerate() {
            if item.is_child() == self.children {
                at.insert(item.key.as_str(), n);
            }
        }
        let now = |n: usize| content(self.item(n).kind, &self.item(n).body_digest);
        let mut before: HashMap<&str, Option<Content>> = HashMap::new();
        for old in &self.olds {
            if old.is_child() == self.children && !old.lost() {
                before.insert(
                    old.cur.key.as_str(),
                    content(old.kind, &old.cur.body_digest),
                );
            }
        }
        // The items with a content that was not at their address before.
        let mut fresh: HashMap<Content, Vec<usize>> = HashMap::new();
        for (&key, &n) in &at {
            if let Some(content) = now(n).filter(|c| before.get(key) != Some(&Some(c.clone()))) {
                fresh.entry(content).or_default().push(n);
            }
        }
        let mut out = HashMap::new();
        for (o, old) in self.olds.iter().enumerate() {
            let fixed = old.kind == EntityKind::Note;
            let module = old.kind == EntityKind::Module;
            let Some(own) = before.get(old.cur.key.as_str()).cloned().flatten() else {
                continue;
            };
            let Some(&here) = at.get(old.cur.key.as_str()) else {
                continue;
            };
            if fixed || old.is_child() != self.children || agrees(old, self.item(here)) {
                continue;
            }
            let short = old.cur.body_tokens.is_none_or(|t| t < self.min_tokens);
            let mut places: BTreeSet<usize> =
                fresh.get(&own).into_iter().flatten().copied().collect();
            places.retain(|&n| {
                let was = before.get(self.item(n).key.as_str()).cloned().flatten();
                let exchanged = was.is_some() && was == now(here);
                let left = module
                    && self.item(here).path == old.cur.path
                    && dir_of(&self.item(n).path) == dir_of(&old.cur.path);
                let counts = if module { left } else { !short || exchanged };
                (!self.children || self.item(n).path == self.item(here).path)
                    && counts
                    && !self.vetoed(old, self.item(n))
            });
            if !places.is_empty() {
                places.insert(here);
                out.insert(o, places);
            }
        }
        out
    }

    /// T1: the same address. An edit in place changes the content, and the entity stays. It does not
    /// stay in two cases, and the later tiers look for it. The content at the address is
    /// [`foreign`](Self::foreign). Or the entity was lost before, and other content is now at its
    /// address. An entity that is [`split`](Self::split) waits for review.
    fn run_address_tier(&mut self, same_file: bool) {
        let foreign = self.foreign();
        let at: HashMap<&str, &Item> = self.items.iter().map(|i| (i.key.as_str(), i)).collect();
        let mut split = self.split();
        split.retain(|&o, _| {
            let old = &self.olds[o];
            self.old_bound[o].is_none()
                && !self.old_frozen[o]
                && !foreign(old, at[old.cur.key.as_str()])
        });
        for (o, places) in split {
            self.hints[o] = Some((Tier::T1, places));
            self.old_frozen[o] = true;
        }
        // A symbol can go to another file: `a/__init__.py` takes the module name of `a.py`. It did
        // not go when the old file still declares it, as one of the files of a unit.
        let elsewhere = |o: &Old, i: &Item| {
            let there = o.cur.path == i.path || i.also_in.contains(&o.cur.path);
            same_file && !there && !agrees(o, i)
        };
        for lost in [false, true] {
            self.run(&Spec {
                tier: Tier::T1,
                old_keys: &|o| {
                    (o.lost() == lost)
                        .then(|| o.cur.key.clone())
                        .into_iter()
                        .collect()
                },
                new_key: &|i| Some(i.key.clone()),
                accept: &|_, _| true,
                sure: &|o, i| match lost {
                    true => agrees(o, i),
                    false => !foreign(o, i) && !elsewhere(o, i),
                },
                narrow: false,
            });
        }
    }

    /// The code tiers, in order, then the children.
    pub fn run_code_tiers(&mut self) {
        let min = self.min_tokens;
        let tokens = move |t: Option<i64>| t.is_some_and(|t| t >= min);
        self.run_address_tier(true);
        let claimed = self.claimed();
        self.run(&Spec {
            tier: Tier::T1H,
            old_keys: &|o| o.older_keys(),
            new_key: &|i| Some(i.key.clone()),
            accept: &|_, _| true,
            sure: &|o, i| returns(o, i) && !claimed(o, i),
            narrow: false,
        });

        // T2f: bind inside a pair of files.
        let pairs = self.pair_files();
        if !pairs.is_empty() {
            let files = &self.input.files;
            // A module has one name for each file, and the name follows the file.
            let place = |path: &str, container: &str, name: &str, kind: &str| {
                let name = if kind == EntityKind::Module.as_str() {
                    ""
                } else {
                    name
                };
                format!("{path}{SEP}{container}{SEP}{name}{SEP}{kind}")
            };
            self.run(&Spec {
                tier: Tier::T2F,
                old_keys: &|o| match pairs.get(&o.cur.path) {
                    Some(to) => vec![place(to, &o.cur.container, &o.cur.name, &o.cur.kind)],
                    None => Vec::new(),
                },
                new_key: &|i| Some(place(&i.path, &i.container, &i.name, i.kind.as_str())),
                accept: &|_, _| true,
                sure: &|_, i| !blank(files.get(&i.path).and_then(Option::as_deref)),
                narrow: true,
            });
        }

        // T2: the same path, name, and kind. Another container needs an equal signature and body.
        let by_place = |path: &str, name: &str, kind: &str| format!("{path}{SEP}{name}{SEP}{kind}");
        self.run(&Spec {
            tier: Tier::T2,
            old_keys: &|o| vec![by_place(&o.cur.path, &o.cur.name, &o.cur.kind)],
            new_key: &|i| Some(by_place(&i.path, &i.name, i.kind.as_str())),
            accept: &|o, i| {
                let same_place = o.cur.container == i.container && o.cur.key != i.key;
                same_place || (same_sig(o, i) && same_body(min, o, i))
            },
            sure: &|_, _| true,
            narrow: true,
        });

        let by_sig = |name: &str, kind: &str, sig: &str| format!("{name}{SEP}{kind}{SEP}{sig}");
        self.run(&Spec {
            tier: Tier::T3,
            old_keys: &|o| match &o.cur.sig_digest {
                Some(sig) if o.kind != EntityKind::Variable => {
                    vec![by_sig(&o.cur.name, &o.cur.kind, sig)]
                }
                _ => Vec::new(),
            },
            new_key: &|i| match &i.sig_digest {
                Some(sig) if !i.variable() => Some(by_sig(&i.name, i.kind.as_str(), sig)),
                _ => None,
            },
            accept: &|o, i| t3_accept(min, o, i),
            sure: &agrees,
            narrow: true,
        });

        self.run(&Spec {
            tier: Tier::T4,
            old_keys: &|o| match &o.cur.body_digest {
                Some(body) if o.kind != EntityKind::Variable && tokens(o.cur.body_tokens) => {
                    vec![body.clone()]
                }
                _ => Vec::new(),
            },
            new_key: &|i| match &i.body_digest {
                Some(body) if !i.variable() && tokens(i.body_tokens) => Some(body.clone()),
                _ => None,
            },
            accept: &|o, i| o.cur.path != i.path,
            sure: &|_, _| true,
            narrow: false,
        });

        let by_body = |path: &str, container: &str, kind: &str, body: &str| {
            format!("{path}{SEP}{container}{SEP}{kind}{SEP}{body}")
        };
        self.run(&Spec {
            tier: Tier::T5,
            old_keys: &|o| match &o.cur.body_digest {
                Some(body) if tokens(o.cur.body_tokens) => {
                    vec![by_body(&o.cur.path, &o.cur.container, &o.cur.kind, body)]
                }
                _ => Vec::new(),
            },
            new_key: &|i| match &i.body_digest {
                Some(body) if tokens(i.body_tokens) => {
                    Some(by_body(&i.path, &i.container, i.kind.as_str(), body))
                }
                _ => None,
            },
            accept: &|o, i| o.cur.name != i.name,
            sure: &|_, _| true,
            narrow: false,
        });
    }

    /// The tiers of the notes: T1, T1h, T2 for a note whose key changed with its path (a
    /// `loci.id` came or went), and M2 (the file moved and has the same hash).
    pub fn run_note_tiers(&mut self) {
        self.run_address_tier(false);
        self.run(&Spec {
            tier: Tier::T1H,
            old_keys: &|o| o.older_keys(),
            new_key: &|i| Some(i.key.clone()),
            accept: &|_, _| true,
            sure: &returns,
            narrow: false,
        });
        // A note with a `loci.id` has the same identity at another path. Another `loci.id` at the
        // same path is another note, so one side must have a path key.
        self.run(&Spec {
            tier: Tier::T2,
            old_keys: &|o| vec![o.cur.path.clone()],
            new_key: &|i| Some(i.path.clone()),
            accept: &|o, i| {
                let by_path = |key: &str| key.starts_with("path:");
                o.cur.key != i.key && (by_path(&o.cur.key) || by_path(&i.key))
            },
            sure: &|_, _| true,
            narrow: false,
        });
        self.run(&Spec {
            tier: Tier::M2,
            old_keys: &|o| o.cur.body_digest.iter().cloned().collect(),
            new_key: &|i| i.body_digest.clone(),
            accept: &|o, i| o.cur.path != i.path,
            sure: &|_, i| !blank(i.body_digest.as_deref()),
            narrow: false,
        });
    }

    /// The tiers of the headings and blocks. The keys of the children hold the entity id of the
    /// note, so the notes must be bound first.
    pub fn run_child_tiers(&mut self) {
        let min = self.min_tokens;
        let tokens = move |t: Option<i64>| t.is_some_and(|t| t >= min);
        self.bind_heading_groups();
        self.run_address_tier(false);
        self.run(&Spec {
            tier: Tier::T1H,
            old_keys: &|o| o.older_keys(),
            new_key: &|i| Some(i.key.clone()),
            accept: &|_, _| true,
            sure: &returns,
            narrow: false,
        });
        // M3: the same block id, unique in the vault, in another note.
        self.run(&Spec {
            tier: Tier::M3,
            old_keys: &|o| match o.kind {
                EntityKind::Block => vec![o.cur.name.clone()],
                _ => Vec::new(),
            },
            new_key: &|i| (i.kind == EntityKind::Block).then(|| i.name.clone()),
            accept: &|o, i| o.parent_id.as_deref() != i.parent_key.as_deref(),
            sure: &agrees,
            narrow: false,
        });
        // M4: the same note and text, unique, under another parent.
        let by_text = |note: &str, text: &str| format!("{note}{SEP}{text}");
        self.run(&Spec {
            tier: Tier::M4,
            old_keys: &|o| match (o.kind, &o.parent_id) {
                (EntityKind::Heading, Some(note)) => vec![by_text(note, &o.cur.name)],
                _ => Vec::new(),
            },
            new_key: &|i| match (i.kind, &i.parent_key) {
                (EntityKind::Heading, Some(note)) => Some(by_text(note, &i.name)),
                _ => None,
            },
            accept: &|o, i| o.cur.container != i.container,
            sure: &|o, i| agrees(o, i) && i.body_tokens != Some(0),
            narrow: false,
        });
        // M5: the same note and parent, the same section digest, unique, other text.
        let by_section =
            |note: &str, parent: &str, digest: &str| format!("{note}{SEP}{parent}{SEP}{digest}");
        self.run(&Spec {
            tier: Tier::M5,
            old_keys: &|o| match (o.kind, &o.parent_id, &o.cur.body_digest) {
                (EntityKind::Heading, Some(note), Some(digest)) if tokens(o.cur.body_tokens) => {
                    vec![by_section(note, &o.cur.container, digest)]
                }
                _ => Vec::new(),
            },
            new_key: &|i| match (i.kind, &i.parent_key, &i.body_digest) {
                (EntityKind::Heading, Some(note), Some(digest)) if tokens(i.body_tokens) => {
                    Some(by_section(note, &i.container, digest))
                }
                _ => None,
            },
            accept: &|o, i| o.cur.name != i.name,
            sure: &|_, _| true,
            narrow: false,
        });
    }

    /// The duplicate group rule (design 7). A group is the headings with equal text under one
    /// parent. The rule applies to a group that has more than one member on either side.
    ///
    /// In a note that did not change, bind the members by ordinal. Else bind them by the digest of
    /// their sections. When one member remains on each side of a group of equal size, at one address,
    /// bind it: it was edited, unless its content is the one of another heading. Leave the rest, because two headings can have changed places: an old
    /// member that remains is `ambiguous`, and a new member that remains gets a new id. The tiers
    /// below skip every member of the group, so no other tier binds one by chance.
    fn bind_heading_groups(&mut self) {
        type Group = (String, String, String);
        let ordinal = |key: &str| {
            key.rsplit_once('#')
                .and_then(|(_, n)| n.parse::<u32>().ok())
                .unwrap_or(0)
        };
        let mut old_groups: BTreeMap<Group, Vec<usize>> = BTreeMap::new();
        for (o, old) in self.olds.iter().enumerate() {
            if old.kind != EntityKind::Heading || self.old_bound[o].is_some() {
                continue;
            }
            if let Some(note) = &old.parent_id {
                let group = (
                    note.clone(),
                    old.cur.container.clone(),
                    old.cur.name.clone(),
                );
                old_groups.entry(group).or_default().push(o);
            }
        }
        let mut new_groups: BTreeMap<Group, Vec<usize>> = BTreeMap::new();
        for (n, item) in self.items.iter().enumerate() {
            if item.kind != EntityKind::Heading || !item.is_child() || self.new_bound[n].is_some() {
                continue;
            }
            if let Some(note) = &item.parent_key {
                let group = (note.clone(), item.container.clone(), item.name.clone());
                new_groups.entry(group).or_default().push(n);
            }
        }
        // The notes with the same content as before.
        let unchanged: HashSet<String> = self
            .old_bound
            .iter()
            .enumerate()
            .filter_map(|(o, bound)| Some((&self.olds[o], self.item(bound.as_ref()?.0))))
            .filter(|(o, i)| i.body_digest.is_some() && o.cur.body_digest == i.body_digest)
            .map(|(o, _)| o.id.clone())
            .collect();
        // The sections of the headings with one text and one list of ancestors, in their order.
        let sections = |groups: &BTreeMap<Group, Vec<usize>>, old: bool| {
            let mut out: HashMap<(String, String), Sections> = HashMap::new();
            for ((note, container, name), members) in groups {
                let whole = match container.as_str() {
                    "" => name.clone(),
                    _ => format!("{container}{SEP}{name}"),
                };
                let mut own: Vec<_> = members
                    .iter()
                    .map(|&m| match old {
                        true => (&self.olds[m].cur.key, &self.olds[m].cur.body_digest),
                        false => (&self.items[m].key, &self.items[m].body_digest),
                    })
                    .map(|(key, digest)| (ordinal(key), digest.clone()))
                    .collect();
                own.sort_unstable();
                out.insert((note.clone(), whole), own);
            }
            out
        };
        let (old_sections, new_sections) =
            (sections(&old_groups, true), sections(&new_groups, false));
        // Every heading above the group is the only one of its text, or it and its equals have
        // the sections that they had, in the same order.
        let steady = |note: &str, container: &str| {
            let ends = container.match_indices(SEP).map(|(at, _)| at);
            ends.chain([container.len()]).all(|end| {
                let above = (note.to_owned(), container[..end].to_owned());
                let (old, new) = (old_sections.get(&above), new_sections.get(&above));
                let one = |s: Option<&Vec<_>>| s.is_none_or(|s| s.len() < 2);
                one(old) && one(new) || old == new
            })
        };
        let foreign = self.foreign();
        let split = self.split();
        for (group, mut olds) in old_groups {
            let Some(mut news) = new_groups.remove(&group) else {
                continue;
            };
            if olds.len() == 1 && news.len() == 1 {
                continue;
            }
            olds.sort_by_key(|&o| ordinal(&self.olds[o].cur.key));
            news.sort_by_key(|&n| ordinal(self.item(n).child_name.as_deref().unwrap_or("")));
            let same_size = olds.len() == news.len();
            let unchanged = same_size && unchanged.contains(&group.0);
            let steady = steady(&group.0, &group.1);
            let (all_olds, all_news) = (olds.clone(), news.clone());
            let mut pairs: Vec<(usize, usize)> = Vec::new();

            // The members that have each digest. Members with equal text and content cannot be told
            // apart, so they bind in their order when their number stays.
            let mut by_digest: BTreeMap<&str, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
            for &o in &olds {
                if let Some(d) = self.olds[o].cur.body_digest.as_deref() {
                    by_digest.entry(d).or_default().0.push(o);
                }
            }
            for &n in &news {
                if let Some(d) = self.item(n).body_digest.as_deref() {
                    by_digest.entry(d).or_default().1.push(n);
                }
            }
            for (_, (os, ns)) in by_digest {
                if unchanged || os.len() != ns.len() || os.len() > 1 && !steady {
                    continue;
                }
                for (&o, &n) in os.iter().zip(&ns) {
                    if !self.vetoed(&self.olds[o], self.item(n)) {
                        pairs.push((o, n));
                    }
                }
            }
            let paired_olds: HashSet<usize> = pairs.iter().map(|p| p.0).collect();
            let paired_news: HashSet<usize> = pairs.iter().map(|p| p.1).collect();
            olds.retain(|o| !paired_olds.contains(o));
            news.retain(|n| !paired_news.contains(n));
            let one_place = same_size
                && olds.len() == 1
                && self.olds[olds[0]].cur.key == self.item(news[0]).key;
            let foreign = one_place && foreign(&self.olds[olds[0]], self.item(news[0]));
            if unchanged || one_place && !foreign && !split.contains_key(&olds[0]) {
                for (&o, &n) in olds.iter().zip(&news) {
                    if !self.vetoed(&self.olds[o], self.item(n)) {
                        pairs.push((o, n));
                    }
                }
            }
            for &(o, n) in &pairs {
                let tier = if self.olds[o].cur.key == self.item(n).key {
                    Tier::T1
                } else {
                    Tier::M5
                };
                self.bind(o, n, tier);
            }
            // The members that remain have candidates but no bind.
            let left: BTreeSet<usize> = all_news
                .iter()
                .copied()
                .filter(|&n| self.new_bound[n].is_none())
                .collect();
            for &o in &all_olds {
                if self.old_bound[o].is_none() && !left.is_empty() {
                    let mut places = left.clone();
                    places.extend(split.get(&o).into_iter().flatten());
                    self.hints[o] = Some((Tier::M5, places));
                }
                self.old_frozen[o] = true;
            }
            for &n in &all_news {
                self.new_frozen[n] = true;
            }
            // The section went to a heading outside the group, and the tiers below look there.
            if foreign {
                self.old_frozen[olds[0]] = false;
                self.new_frozen[news[0]] = false;
            }
        }
    }

    /// Pair each vanished file with one new file (tier T2f). The map goes from the old path to
    /// the new path.
    fn pair_files(&self) -> HashMap<String, String> {
        // The paths that hold an unbound old entity, and the paths of every old entity.
        let mut gone: BTreeSet<&str> = BTreeSet::new();
        let mut known: HashSet<&str> = HashSet::new();
        for (o, old) in self.olds.iter().enumerate() {
            known.insert(old.cur.path.as_str());
            if !old.is_child()
                && self.old_bound[o].is_none()
                && !self.input.files.contains_key(&old.cur.path)
            {
                gone.insert(old.cur.path.as_str());
            }
        }
        if gone.is_empty() {
            return HashMap::new();
        }
        let old_files = self.input.old_files.as_ref();
        let fresh = |path: &str| {
            !known.contains(path) && old_files.is_none_or(|files| !files.contains_key(path))
        };
        // The new paths with a declaration that no old entity bound.
        let mut targets: BTreeSet<&str> = BTreeSet::new();
        for (n, item) in self.input.items.iter().enumerate() {
            if !item.is_child() && self.new_bound[n].is_none() && fresh(&item.path) {
                targets.insert(item.path.as_str());
            }
        }
        // A file without a declaration still has a hash. A module entity is a declaration, so
        // the targets above cover each file of a language that gives a module symbol. Add the
        // other fresh files, so that a hash can pair them.
        for path in self.input.files.keys() {
            if fresh(path) {
                targets.insert(path.as_str());
            }
        }
        let mut pairs: HashMap<String, String> = HashMap::new();

        // By the hash of the file.
        if let Some(old_files) = old_files {
            let mut old_by_hash: HashMap<&str, Vec<&str>> = HashMap::new();
            for path in &gone {
                if let Some(hash) = old_files.get(*path) {
                    old_by_hash.entry(hash.as_str()).or_default().push(path);
                }
            }
            let mut new_by_hash: HashMap<&str, Vec<&str>> = HashMap::new();
            for path in &targets {
                if let Some(Some(hash)) = self.input.files.get(*path) {
                    new_by_hash.entry(hash.as_str()).or_default().push(path);
                }
            }
            for (hash, from) in &old_by_hash {
                if let (&[from], Some(&[to])) =
                    (from.as_slice(), new_by_hash.get(hash).map(|v| v.as_slice()))
                {
                    pairs.insert(from.to_owned(), to.to_owned());
                }
            }
        }

        // By the probe: at least 2 entities of the old path bind uniquely to one new path by
        // T3 or T4, and none binds to another path.
        let paired_from: HashSet<&str> = pairs.keys().map(String::as_str).collect();
        let paired_to: HashSet<&str> = pairs.values().map(String::as_str).collect();
        let probe_to = |path: &str| targets.contains(path) && !paired_to.contains(path);
        let probe_from = |path: &str| gone.contains(path) && !paired_from.contains(path);
        let sig_key = |name: &str, kind: &str, sig: &str| format!("{name}{SEP}{kind}{SEP}{sig}");
        let min = self.min_tokens;
        let tokens = move |t: Option<i64>| t.is_some_and(|t| t >= min);
        let specs = [
            Spec {
                tier: Tier::T3,
                old_keys: &|o| match &o.cur.sig_digest {
                    Some(sig) if o.kind != EntityKind::Variable && probe_from(&o.cur.path) => {
                        vec![sig_key(&o.cur.name, &o.cur.kind, sig)]
                    }
                    _ => Vec::new(),
                },
                new_key: &|i| match &i.sig_digest {
                    Some(sig) if !i.variable() && probe_to(&i.path) => {
                        Some(sig_key(&i.name, i.kind.as_str(), sig))
                    }
                    _ => None,
                },
                accept: &|o, i| t3_accept(min, o, i),
                sure: &agrees,
                narrow: true,
            },
            Spec {
                tier: Tier::T4,
                old_keys: &|o| match &o.cur.body_digest {
                    Some(body)
                        if o.kind != EntityKind::Variable
                            && tokens(o.cur.body_tokens)
                            && probe_from(&o.cur.path) =>
                    {
                        vec![body.clone()]
                    }
                    _ => Vec::new(),
                },
                new_key: &|i| match &i.body_digest {
                    Some(body) if !i.variable() && tokens(i.body_tokens) && probe_to(&i.path) => {
                        Some(body.clone())
                    }
                    _ => None,
                },
                accept: &|o, i| o.cur.path != i.path,
                sure: &|_, _| true,
                narrow: false,
            },
        ];
        // For each old path: the new path of each bound entity.
        let mut hits: BTreeMap<&str, BTreeMap<&str, HashSet<usize>>> = BTreeMap::new();
        for spec in &specs {
            let (found, _) = self.find(spec);
            let sure = |&(o, n): &(usize, usize)| (spec.sure)(&self.olds[o], self.item(n));
            for (o, n) in found.into_iter().filter(sure) {
                hits.entry(self.olds[o].cur.path.as_str())
                    .or_default()
                    .entry(self.item(n).path.as_str())
                    .or_default()
                    .insert(o);
            }
        }
        let mut by_target: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut chosen: Vec<(&str, &str)> = Vec::new();
        for (from, to) in &hits {
            if to.len() == 1 {
                let (path, bound) = to.iter().next().expect("one target");
                if bound.len() >= 2 {
                    by_target.entry(path).or_default().push(from);
                    chosen.push((from, path));
                }
            }
        }
        for (from, to) in chosen {
            if by_target[to].len() == 1 {
                pairs.insert(from.to_owned(), to.to_owned());
            }
        }
        pairs
    }
}
