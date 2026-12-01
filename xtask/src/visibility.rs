// Cairn - High-performance Windows file search engine
// Copyright (c) 2026 Cairn Contributors
// SPDX-License-Identifier: Apache-2.0

//! Effective visibility for comment exemptions: only items reachable from a library target
//! through public modules or public re-exports count as workspace-public API documentation.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use syn::parse::Parser;
use syn::{Attribute, Item, Meta, UseTree, Visibility};

pub(crate) struct VisibilityIndex {
    public_files: BTreeSet<PathBuf>,
    reexported_names: BTreeMap<PathBuf, BTreeSet<String>>,
    public_types: BTreeSet<String>,
}

impl VisibilityIndex {
    pub(crate) fn build(
        workspace: &Path,
        parsed: &BTreeMap<PathBuf, &syn::File>,
    ) -> Result<Self, String> {
        let mut parsed_by_path = BTreeMap::new();
        for (file, file_ast) in parsed {
            let canonical =
                fs::canonicalize(file).map_err(|err| format!("{}: {err}", file.display()))?;
            parsed_by_path.insert(canonical, *file_ast);
        }

        let mut index = Self {
            public_files: BTreeSet::new(),
            reexported_names: BTreeMap::new(),
            public_types: BTreeSet::new(),
        };

        for manifest in xtask::versioning::workspace_members(workspace)? {
            let Some(crate_root) = manifest.parent() else {
                continue;
            };
            let Ok(crate_root) = fs::canonicalize(crate_root) else {
                continue;
            };
            let Some(lib_root) = lib_root(&crate_root) else {
                continue;
            };
            let Ok(lib_root) = fs::canonicalize(lib_root) else {
                continue;
            };
            if !parsed_by_path.contains_key(&lib_root) {
                continue;
            }
            let base = lib_root.parent().unwrap_or(&crate_root);
            let mut context = CrateContext::new(&parsed_by_path, base);
            context.build(&lib_root);
            index.public_files.extend(context.public_files);
            for (file, names) in context.reexported_names {
                index
                    .reexported_names
                    .entry(file)
                    .or_default()
                    .extend(names);
            }
            index.public_types.extend(context.public_types);
        }

        Ok(index)
    }

    pub(crate) fn is_public_file(&self, file: &Path) -> bool {
        fs::canonicalize(file).is_ok_and(|canonical| self.public_files.contains(&canonical))
    }

    pub(crate) fn reexported_names(&self, file: &Path) -> Option<&BTreeSet<String>> {
        let canonical = fs::canonicalize(file).ok()?;
        self.reexported_names.get(&canonical)
    }

    pub(crate) fn public_types(&self) -> &BTreeSet<String> {
        &self.public_types
    }
}

fn lib_root(crate_root: &Path) -> Option<PathBuf> {
    let manifest = fs::read_to_string(crate_root.join("Cargo.toml")).ok()?;
    let manifest: toml::Value = toml::from_str(&manifest).ok()?;
    if let Some(path) = manifest
        .get("lib")
        .and_then(|lib| lib.get("path"))
        .and_then(|path| path.as_str())
    {
        let path = crate_root.join(path);
        return path.is_file().then_some(path);
    }
    let default = crate_root.join("src/lib.rs");
    default.is_file().then_some(default)
}

struct CrateContext<'a> {
    parsed: &'a BTreeMap<PathBuf, &'a syn::File>,
    base: &'a Path,
    module_files: BTreeMap<Vec<String>, PathBuf>,
    public_files: BTreeSet<PathBuf>,
    reexported_names: BTreeMap<PathBuf, BTreeSet<String>>,
    public_types: BTreeSet<String>,
}

impl<'a> CrateContext<'a> {
    fn new(parsed: &'a BTreeMap<PathBuf, &'a syn::File>, base: &'a Path) -> Self {
        Self {
            parsed,
            base,
            module_files: BTreeMap::new(),
            public_files: BTreeSet::new(),
            reexported_names: BTreeMap::new(),
            public_types: BTreeSet::new(),
        }
    }

    fn build(&mut self, lib_root: &Path) {
        let mut visiting = BTreeSet::new();
        self.visit_graph(lib_root, &[], &mut visiting);
        self.visit_public(lib_root, &[], true, false);
        self.collect_public_types();
    }

    fn visit_graph(&mut self, file: &Path, path: &[String], visiting: &mut BTreeSet<PathBuf>) {
        if !visiting.insert(file.to_path_buf()) {
            return;
        }
        self.module_files.insert(path.to_vec(), file.to_path_buf());
        if let Some(file_ast) = self.parsed.get(file) {
            self.collect_graph_items(&file_ast.items, file, path, visiting);
        }
        visiting.remove(file);
    }

    fn collect_graph_items(
        &mut self,
        items: &[Item],
        file: &Path,
        path: &[String],
        visiting: &mut BTreeSet<PathBuf>,
    ) {
        for item in items {
            let Item::Mod(module) = item else {
                continue;
            };
            let mut child_path = path.to_vec();
            child_path.push(module.ident.to_string());
            if self.module_files.contains_key(&child_path) {
                continue;
            }
            self.module_files
                .insert(child_path.clone(), file.to_path_buf());
            if let Some((_, items)) = &module.content {
                self.collect_graph_items(items, file, &child_path, visiting);
            } else if let Some(child_file) =
                resolve_module_file(module, &child_path, self.base, file, self.parsed)
            {
                self.visit_graph(&child_file, &child_path, visiting);
            }
        }
    }

    fn visit_public(&mut self, file: &Path, path: &[String], public: bool, cfg_test: bool) {
        if public && !cfg_test {
            self.public_files.insert(file.to_path_buf());
        }
        let Some(file_ast) = self.parsed.get(file) else {
            return;
        };
        self.collect_public_items(&file_ast.items, path, public, cfg_test);
    }

    fn collect_public_items(
        &mut self,
        items: &[Item],
        path: &[String],
        public: bool,
        cfg_test: bool,
    ) {
        for item in items {
            match item {
                Item::Mod(module) => {
                    let cfg_test = cfg_test || has_cfg_test(&module.attrs);
                    let child_public = public && is_public(&module.vis) && !cfg_test;
                    let mut child_path = path.to_vec();
                    child_path.push(module.ident.to_string());
                    if let Some((_, items)) = &module.content {
                        self.collect_public_items(items, &child_path, child_public, cfg_test);
                    } else if let Some(child_file) = self.module_files.get(&child_path).cloned() {
                        self.visit_public(&child_file, &child_path, child_public, cfg_test);
                    }
                }
                Item::Use(item_use) if public && !cfg_test && is_public(&item_use.vis) => {
                    self.collect_use(&item_use.tree, path);
                }
                _ => {}
            }
        }
    }

    fn collect_use(&mut self, tree: &UseTree, current: &[String]) {
        let mut leaves = Vec::new();
        flatten_use(tree, &mut Vec::new(), &mut leaves);
        for (path, leaf) in leaves {
            match leaf {
                UseLeaf::Glob => {
                    if let Some(target) = self.resolve_module(&path, current)
                        && let Some(file) = self.module_files.get(&target)
                    {
                        self.public_files.insert(file.clone());
                    }
                }
                UseLeaf::Name => {
                    let Some((name, base)) = path.split_last() else {
                        continue;
                    };
                    if name == "self" {
                        if let Some(target) = self.resolve_module(base, current)
                            && let Some(file) = self.module_files.get(&target)
                        {
                            self.public_files.insert(file.clone());
                        }
                        continue;
                    }
                    let Some(target) = self.resolve_module(base, current) else {
                        continue;
                    };
                    let Some(file) = self.module_files.get(&target).cloned() else {
                        continue;
                    };
                    if let Some(module_file) = self.module_files.get(&path) {
                        self.public_files.insert(module_file.clone());
                    } else {
                        self.reexported_names
                            .entry(file)
                            .or_default()
                            .insert(name.clone());
                    }
                }
            }
        }
    }

    fn resolve_module(&self, segments: &[String], current: &[String]) -> Option<Vec<String>> {
        if segments.is_empty() {
            return Some(current.to_vec());
        }
        match segments[0].as_str() {
            "crate" => Some(segments[1..].to_vec()),
            "self" => {
                let mut path = current.to_vec();
                path.extend_from_slice(&segments[1..]);
                Some(path)
            }
            "super" => {
                let mut path = current.to_vec();
                let mut rest = segments;
                while rest.first().is_some_and(|segment| segment == "super") {
                    path.pop();
                    rest = &rest[1..];
                }
                path.extend_from_slice(rest);
                Some(path)
            }
            _ => {
                let mut joined = current.to_vec();
                joined.extend_from_slice(segments);
                if self.module_files.contains_key(&joined) {
                    Some(joined)
                } else if self.module_files.contains_key(segments) {
                    Some(segments.to_vec())
                } else {
                    None
                }
            }
        }
    }

    fn collect_public_types(&mut self) {
        for file in &self.public_files {
            if let Some(file_ast) = self.parsed.get(file) {
                collect_pub_type_names(&file_ast.items, &mut self.public_types);
            }
        }
        for names in self.reexported_names.values() {
            self.public_types.extend(names.iter().cloned());
        }
    }
}

enum UseLeaf {
    Name,
    Glob,
}

fn flatten_use(tree: &UseTree, prefix: &mut Vec<String>, leaves: &mut Vec<(Vec<String>, UseLeaf)>) {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            flatten_use(&path.tree, prefix, leaves);
            prefix.pop();
        }
        UseTree::Name(name) => {
            let mut path = prefix.clone();
            path.push(name.ident.to_string());
            leaves.push((path, UseLeaf::Name));
        }
        UseTree::Rename(rename) => {
            let mut path = prefix.clone();
            path.push(rename.ident.to_string());
            leaves.push((path, UseLeaf::Name));
        }
        UseTree::Glob(_) => leaves.push((prefix.clone(), UseLeaf::Glob)),
        UseTree::Group(group) => {
            for tree in &group.items {
                flatten_use(tree, prefix, leaves);
            }
        }
    }
}

fn resolve_module_file(
    module: &syn::ItemMod,
    module_path: &[String],
    base: &Path,
    parent: &Path,
    parsed: &BTreeMap<PathBuf, &syn::File>,
) -> Option<PathBuf> {
    if let Some(path) = path_attr(&module.attrs) {
        let candidate = parent.parent()?.join(path);
        return canonical_existing(candidate, parsed);
    }
    let mut stem = base.to_path_buf();
    for segment in module_path {
        stem.push(segment);
    }
    if let Some(file) = canonical_existing(stem.with_extension("rs"), parsed) {
        return Some(file);
    }
    canonical_existing(stem.join("mod.rs"), parsed)
}

fn canonical_existing(path: PathBuf, parsed: &BTreeMap<PathBuf, &syn::File>) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    parsed.contains_key(&canonical).then_some(canonical)
}

fn path_attr(attrs: &[Attribute]) -> Option<String> {
    attrs.iter().find_map(|attr| {
        if !attr.path().is_ident("path") {
            return None;
        }
        let Meta::NameValue(name_value) = &attr.meta else {
            return None;
        };
        let syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) = &name_value.value
        else {
            return None;
        };
        Some(value.value())
    })
}

pub(crate) fn has_cfg_test(attrs: &[Attribute]) -> bool {
    attrs
        .iter()
        .any(|attr| attr.path().is_ident("cfg") && cfg_requires_test(&attr.meta))
}

fn cfg_requires_test(meta: &Meta) -> bool {
    match meta {
        Meta::Path(path) => path.is_ident("test"),
        Meta::List(list) => {
            let Some(name) = list.path.get_ident() else {
                return false;
            };
            let Ok(nested) = syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
            else {
                return false;
            };
            match name.to_string().as_str() {
                "cfg" | "all" => nested.iter().any(cfg_requires_test),
                "any" => !nested.is_empty() && nested.iter().all(cfg_requires_test),
                _ => false,
            }
        }
        Meta::NameValue(_) => false,
    }
}

fn is_public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

fn collect_pub_type_names(items: &[Item], names: &mut BTreeSet<String>) {
    for item in items {
        match item {
            Item::Mod(module) => {
                if let Some((_, items)) = &module.content {
                    collect_pub_type_names(items, names);
                }
            }
            Item::Struct(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Enum(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Union(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Trait(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            Item::Type(item) if is_public(&item.vis) => {
                names.insert(item.ident.to_string());
            }
            _ => {}
        }
    }
}
