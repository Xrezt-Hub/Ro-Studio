//! Collision groups (PhysicsService): the registered group names and which
//! pairs don't collide. In Roblox they are set on the server and replicated,
//! and both the physics and spatial queries (RaycastParams / OverlapParams
//! CollisionGroup) obey them; here one table is shared by the server and
//! client runtimes and the physics of a Play session.
//!
//! Roblox allows 32 groups (PhysicsService:GetMaxCollisionGroups), which maps
//! one to one onto rapier's 32-bit interaction groups: a part is a member of
//! its group's bit and collides with the bits of the groups that collide with
//! its own.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

pub const MAX_GROUPS: usize = 32; // "Cannot register more than 32 collision groups."
pub const DEFAULT: &str = "Default";
pub const MAX_NAME_LEN: usize = 100; // "Collision group name length cannot exceed %zu chars", 0x64

/// Studio's name check before registering, renaming or removing a group
/// empty, "Default" and over 100 bytes refused.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Collision group requires a valid name.".into());
    }
    if name == DEFAULT {
        return Err("Can not use/change the Default collision group.".into());
    }
    if name.len() > MAX_NAME_LEN {
        return Err(format!(
            "Collision group name length cannot exceed {MAX_NAME_LEN} chars"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct CollisionGroups {
    /// Registered names; the index is the group's id (Default is 0).
    names: Vec<String>,
    /// Unordered pairs set not to collide (a ≤ b).
    off: HashSet<(String, String)>,
    /// Bumped on every change (the physics re-applies groups when it moves).
    pub version: u64,
}

pub type Shared = Arc<Mutex<CollisionGroups>>;

pub fn shared() -> Shared {
    Arc::new(Mutex::new(CollisionGroups::default()))
}

/// Creates a shared `CollisionGroups` table initialized from `doc`'s `PhysicsService`.
pub fn shared_from_doc(doc: &crate::doc::Document) -> Shared {
    Arc::new(Mutex::new(CollisionGroups::load_from_doc(doc)))
}

impl Default for CollisionGroups {
    fn default() -> Self {
        CollisionGroups {
            names: vec![DEFAULT.to_string()],
            off: HashSet::new(),
            version: 0,
        }
    }
}

fn pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

struct SerializedGroup<'a> {
    name: &'a str,
    slot: u32,
    mask: u32,
}

/// Parses a 32-bit collision bitmask encoded as signed decimal (`-1`), unsigned
/// decimal (`4294967295`), or wider signed integer.
fn decode_collision_mask(text: &str) -> Option<u32> {
    let t = text.trim();
    t.parse::<i32>()
        .map(|v| v as u32)
        .or_else(|_| t.parse::<u32>())
        .or_else(|_| t.parse::<i64>().map(|v| v as u32))
        .ok()
}

fn parse_group_record(record: &str) -> Option<SerializedGroup<'_>> {
    let mut fields = record.split('^');
    let name = fields.next()?;
    let slot_raw = fields.next()?;
    let mask_raw = fields.next()?;
    if fields.next().is_some() || name.is_empty() || name.len() > MAX_NAME_LEN {
        return None;
    }
    let slot: u32 = slot_raw.trim().parse().ok()?;
    if (slot as usize) >= MAX_GROUPS {
        return None;
    }
    let mask = decode_collision_mask(mask_raw)?;
    Some(SerializedGroup { name, slot, mask })
}

impl CollisionGroups {
    /// Decodes the backslash-delimited `PhysicsService.CollisionGroups` wire
    /// format (`Name^Slot^Mask\...`) into a `CollisionGroups` table.
    pub fn from_serialized(raw: &str) -> Self {
        let mut table = CollisionGroups::default();
        if raw.is_empty() {
            return table;
        }

        let mut parsed: Vec<SerializedGroup<'_>> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for chunk in raw.split('\\').filter(|s| !s.is_empty()) {
            let Some(rec) = parse_group_record(chunk) else {
                continue;
            };
            if seen.insert(rec.name) {
                parsed.push(rec);
            }
        }
        if parsed.is_empty() {
            return table;
        }
        if !seen.contains(DEFAULT) {
            parsed.push(SerializedGroup {
                name: DEFAULT,
                slot: 0,
                mask: u32::MAX,
            });
        }
        parsed.sort_by_key(|r| r.slot);

        let mut active: Vec<&SerializedGroup<'_>> = Vec::with_capacity(parsed.len().min(MAX_GROUPS));
        for rec in &parsed {
            if rec.name == DEFAULT {
                active.push(rec);
            } else if table.names.len() < MAX_GROUPS && !table.is_registered(rec.name) {
                table.names.push(rec.name.to_owned());
                active.push(rec);
            }
        }

        for (i, a) in active.iter().enumerate() {
            for b in &active[i..] {
                let a_allows_b = (a.mask & (1u32 << b.slot)) != 0;
                let b_allows_a = (b.mask & (1u32 << a.slot)) != 0;
                if !(a_allows_b && b_allows_a) {
                    table.off.insert(pair(a.name, b.name));
                }
            }
        }

        if table.names.len() > 1 || !table.off.is_empty() {
            table.version = 1;
        }
        table
    }

    /// Reads `PhysicsService.CollisionGroups` from `doc`, returning the default
    /// table when the service or property is missing.
    pub fn load_from_doc(doc: &crate::doc::Document) -> Self {
        let Some(svc) = doc.find_child(doc.dom.root_ref(), "PhysicsService") else {
            return Self::default();
        };
        match doc.prop(svc, "CollisionGroups") {
            Some(rbx_dom_weak::types::Variant::String(s)) => Self::from_serialized(&s),
            Some(rbx_dom_weak::types::Variant::BinaryString(b)) => {
                std::str::from_utf8(b.as_ref())
                    .map(Self::from_serialized)
                    .unwrap_or_default()
            }
            _ => Self::default(),
        }
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn id(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name)
    }

    pub fn is_registered(&self, name: &str) -> bool {
        self.id(name).is_some()
    }

    /// PhysicsService:RegisterCollisionGroup: the name check,
    /// then at most 32 groups (Default counts), then no duplicate names.
    pub fn register(&mut self, name: &str) -> Result<(), String> {
        check_name(name)?;
        if self.names.len() >= MAX_GROUPS {
            return Err("Cannot register more than 32 collision groups.".into());
        }
        if self.is_registered(name) {
            return Err("Could not register collision group, the name already exists.".into());
        }
        self.names.push(name.to_string());
        self.version += 1;
        Ok(())
    }

    /// CollisionGroupSetCollidable: both groups registered
    /// (Default included).
    pub fn set_collidable_checked(&mut self, a: &str, b: &str, on: bool) -> Result<(), String> {
        if !self.is_registered(a) || !self.is_registered(b) {
            return Err("Both collision groups must be registered.".into());
        }
        self.set_collidable(a, b, on);
        Ok(())
    }

    pub fn unregister(&mut self, name: &str) {
        if name == DEFAULT {
            return;
        }
        if let Some(i) = self.id(name) {
            self.names.remove(i);
            self.off.retain(|(a, b)| a != name && b != name);
            self.version += 1;
        }
    }

    pub fn rename(&mut self, from: &str, to: &str) {
        if let Some(i) = self.id(from) {
            self.names[i] = to.to_string();
            self.off = self
                .off
                .drain()
                .map(|(a, b)| {
                    let r = |s: String| if s == from { to.to_string() } else { s };
                    pair(&r(a), &r(b))
                })
                .collect();
            self.version += 1;
        }
    }

    pub fn set_collidable(&mut self, a: &str, b: &str, on: bool) {
        let p = pair(a, b);
        let changed = if on {
            self.off.remove(&p)
        } else {
            self.off.insert(p)
        };
        if changed {
            self.version += 1;
        }
    }

    pub fn collidable(&self, a: &str, b: &str) -> bool {
        !self.off.contains(&pair(a, b))
    }

    /// Groups set not to collide with `group`.
    pub fn uncollidable_with(&self, group: &str) -> Vec<String> {
        self.off
            .iter()
            .filter_map(|(a, b)| {
                if a == group {
                    Some(b.clone())
                } else if b == group {
                    Some(a.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// (membership, filter) bits for a part in `group` (an unregistered
    /// name counts as Default, as Roblox treats it).
    pub fn bits(&self, group: &str) -> (u32, u32) {
        let name = if self.is_registered(group) { group } else { DEFAULT };
        let me = self.id(name).unwrap_or(0);
        let mut filter = 0u32;
        for (i, other) in self.names.iter().enumerate() {
            if self.collidable(name, other) {
                filter |= 1 << i;
            }
        }
        (1 << me, filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_and_bits() {
        let mut g = CollisionGroups::default();
        assert!(g.register("WeaponRay").is_ok());
        assert!(g.register("PlayerClip").is_ok());
        assert!(g.register("PlayerClip").unwrap_err().contains("already exists"));
        assert!(g.register("Default").unwrap_err().contains("Default"));
        assert!(g.register("").is_err());
        assert!(g.register(&"x".repeat(101)).is_err());
        assert!(g.set_collidable_checked("WeaponRay", "Nope", false).is_err());
        g.set_collidable("WeaponRay", "PlayerClip", false);
        assert!(!g.collidable("PlayerClip", "WeaponRay"));
        assert!(g.collidable("WeaponRay", "Default"));
        let (m, f) = g.bits("WeaponRay");
        assert_eq!(m, 0b010);
        assert_eq!(f, 0b011);
        // Unknown names act as Default.
        assert_eq!(g.bits("Nope"), (1, 0b111));
        g.rename("PlayerClip", "Clip");
        assert!(!g.collidable("Clip", "WeaponRay"));
        g.unregister("Clip");
        assert_eq!(g.names().len(), 2);
        for i in 0..40 {
            let _ = g.register(&format!("G{i}"));
        }
        assert_eq!(g.names().len(), MAX_GROUPS);
        assert!(g.register("More").unwrap_err().contains("more than 32"));
    }

    #[test]
    fn parse_serialized_collision_group_string() {
        let g = CollisionGroups::from_serialized("Default^0^-1\\Chars^1^-3\\Bullets^2^-2");
        assert_eq!(g.names(), &["Default", "Chars", "Bullets"]);
        assert!(g.collidable("Default", "Default"));
        assert!(g.collidable("Default", "Chars"));
        assert!(!g.collidable("Default", "Bullets"));
        assert!(!g.collidable("Chars", "Chars"));
        assert!(g.collidable("Chars", "Bullets"));
        assert!(g.collidable("Bullets", "Bullets"));
        assert_eq!(g.version, 1);

        let g2 = CollisionGroups::from_serialized("Default^0^4294967295\\NoCollide^7^0");
        assert_eq!(g2.names(), &["Default", "NoCollide"]);
        assert!(!g2.collidable("Default", "NoCollide"));
        assert!(!g2.collidable("NoCollide", "NoCollide"));
    }
}
