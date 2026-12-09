use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use crate::ts::exports::ReExport;

#[derive(Clone, Debug, Default)]
pub(super) struct Input {
    pub entries: Vec<(String, Vec<String>)>,
    pub imports: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Debug)]
pub(super) struct Def {
    pub name: String,
    pub kind: &'static str,
    pub line: u32,
    pub reason: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SeamItem {
    pub package: String,
    pub name: String,
    pub kind: &'static str,
    pub at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub bridgeable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

type Exported = BTreeMap<String, (String, Def)>;

struct Walk<'a> {
    root: &'a Path,
    input: &'a Input,
    defs: &'a mut dyn FnMut(&str) -> Vec<Def>,
    memo: BTreeMap<String, Exported>,
    visiting: BTreeSet<String>,
}

impl Walk<'_> {
    fn exported(&mut self, file: &str) -> Exported {
        if let Some(found) = self.memo.get(file) {
            return found.clone();
        }
        if !self.visiting.insert(file.to_string()) {
            return Exported::new();
        }
        let mut out = Exported::new();
        for d in (self.defs)(file) {
            out.entry(d.name.clone())
                .or_insert_with(|| (file.to_string(), d));
        }
        let code = super::read_source(&self.root.join(file))
            .map(|(text, _)| crate::ts::script_of(file, &text))
            .unwrap_or_default();
        for r in crate::ts::exports::reexports(file, &code) {
            let (spec, names) = match &r {
                ReExport::All(spec) => (spec, None),
                ReExport::Named(spec, names) => (spec, Some(names)),
            };
            let Some(target) = self
                .input
                .imports
                .get(file)
                .and_then(|m| m.get(spec))
                .cloned()
            else {
                continue;
            };
            let there = self.exported(&target);
            match names {
                None => {
                    for (name, def) in there {
                        if name != "default" {
                            out.entry(name).or_insert(def);
                        }
                    }
                }
                Some(names) => {
                    for (local, public) in names {
                        if let Some(def) = there.get(local) {
                            out.entry(public.clone()).or_insert_with(|| def.clone());
                        }
                    }
                }
            }
        }
        self.visiting.remove(file);
        self.memo.insert(file.to_string(), out.clone());
        out
    }
}

pub(super) fn items(
    root: &Path,
    input: &Input,
    unit_of: &BTreeMap<String, String>,
    defs: &mut dyn FnMut(&str) -> Vec<Def>,
) -> Vec<SeamItem> {
    let mut walk = Walk {
        root,
        input,
        defs,
        memo: BTreeMap::new(),
        visiting: BTreeSet::new(),
    };
    let mut out: BTreeMap<(String, String), SeamItem> = BTreeMap::new();
    for (package, entries) in &input.entries {
        for entry in entries {
            for (name, (file, def)) in walk.exported(entry) {
                out.entry((package.clone(), name.clone()))
                    .or_insert_with(|| SeamItem {
                        package: package.clone(),
                        name,
                        kind: def.kind,
                        at: format!("{file}:{}", def.line),
                        unit: unit_of.get(&file).cloned(),
                        bridgeable: def.reason.is_none(),
                        reason: def.reason.clone(),
                    });
            }
        }
    }
    out.into_values().collect()
}
