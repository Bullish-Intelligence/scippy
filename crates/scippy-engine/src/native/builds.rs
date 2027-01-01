//! Which modules the manifests of the project build.

use std::collections::BTreeMap;

use super::table::{BuildSpec, ExportTable};
use crate::packages::Packages;
use crate::roots::{dir_of, place, values};

/// One module that a manifest builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Build {
    pub name: Vec<String>,
    /// The folder of the manifest that names the module.
    pub home: String,
    /// The folder of the crate that the build compiles.
    pub krate: String,
    pub source: Option<String>,
}

/// A manifest that can name modules.
pub(crate) struct Naming<'a> {
    pub path: &'a str,
    pub value: toml::Value,
}

/// The modules of these manifests. `crate_manifest` is the file name of the manifest of a crate.
/// A name that the builds of two crates share is no module: neither one is certain.
pub(crate) fn builds(
    table: &ExportTable,
    manifests: &[Naming<'_>],
    packages: &Packages,
    crate_manifest: &str,
) -> Vec<Build> {
    let mut found = Vec::new();
    for spec in &table.builds {
        for manifest in manifests {
            if manifest.path.rsplit('/').next() == Some(spec.manifest.as_str()) {
                of_manifest(spec, manifest, packages, crate_manifest, &mut found);
            }
        }
    }
    let mut by_name: BTreeMap<Vec<String>, Vec<Build>> = BTreeMap::new();
    for build in found {
        let all = by_name.entry(build.name.clone()).or_default();
        if !all.contains(&build) {
            all.push(build);
        }
    }
    by_name
        .into_values()
        .filter(|all| all.iter().all(|b| b.krate == all[0].krate))
        .filter_map(|all| all.into_iter().next())
        .collect()
}

fn of_manifest(
    spec: &BuildSpec,
    manifest: &Naming<'_>,
    packages: &Packages,
    crate_manifest: &str,
    found: &mut Vec<Build>,
) {
    let home = dir_of(manifest.path);
    let text = |value: &toml::Value, key: &str| value.get(key)?.as_str().map(str::to_owned);
    let mut tables: Vec<&toml::Value> = Vec::new();
    for value in values(&manifest.value, &spec.at) {
        match value.as_array() {
            Some(list) => tables.extend(list),
            None => tables.push(value),
        }
    }
    let empty = toml::Value::Table(toml::Table::new());
    let said = spec.also_when.as_ref().is_some_and(|(key, is)| {
        let found = values(&manifest.value, key);
        found.iter().any(|v| v.as_str() == Some(is))
    });
    if tables.is_empty() && said {
        tables.push(&empty);
    }
    let key = |key: &Option<String>, table: &toml::Value| text(table, key.as_ref()?);
    // Of the entries of one name, those that name their crate say more.
    let names_crate = |name: &Option<String>| {
        let same = tables.iter().filter(|t| text(t, &spec.name) == *name);
        same.into_iter().any(|t| key(&spec.krate, t).is_some())
    };
    for table in &tables {
        let name = text(table, &spec.name);
        let krate = key(&spec.krate, table);
        if krate.is_none() && name.is_some() && names_crate(&name) {
            continue;
        }
        let krate = krate.unwrap_or_else(|| crate_manifest.to_owned());
        let Some(krate) = place(home, &krate) else {
            continue;
        };
        let krate = dir_of(&krate).to_owned();
        let Some(library) = packages.library(&krate) else {
            continue;
        };
        let name = name.or_else(|| spec.library_name.then(|| library.to_owned()));
        let Some(name) = name else {
            continue;
        };
        let name: Vec<String> = name.split('.').map(str::to_owned).collect();
        let word = |part: &String| {
            !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_')
        };
        if !name.iter().all(word) {
            continue;
        }
        let source = key(&spec.source, table).and_then(|s| place(home, &s));
        found.push(Build {
            name,
            home: home.to_owned(),
            krate,
            source,
        });
    }
}
