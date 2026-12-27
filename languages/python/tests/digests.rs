//! The declaration digests of the Python pack, as the snapshot reports them.

use std::collections::BTreeMap;
use std::fs;

use scippy_core::{Digests, IndexRequest, PreparedWorkspace, analyze};
use scippy_model::{Declaration, Entity};
use scippy_python::PythonScippyPack;

const BASE: &str = "\
class Box:
    def put(self, item, count=1):
        total = item * count
        return total


def top(a, b):
    \"\"\"Add.\"\"\"
    return a + b


x = 1
";

/// Index one file. Return its entities by name.
fn entities(source: &str) -> BTreeMap<String, Entity> {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("project");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("m.py"), source).unwrap();
    let request = IndexRequest::new(&root, scratch.path().join("index.scip"));
    let result = PreparedWorkspace::new(&request, &[&PythonScippyPack])
        .and_then(|workspace| analyze(&workspace))
        .unwrap();
    let entities = result.snapshot().entities.iter();
    entities.map(|e| (e.name.clone(), e.clone())).collect()
}

/// The record of a declaration that has one, and its digests.
fn decl(source: &str, name: &str) -> (Declaration, Option<Digests>) {
    let entity = entities(source).remove(name);
    let entity = entity.unwrap_or_else(|| panic!("no `{name}`"));
    let record = entity.declaration;
    (
        record.unwrap_or_else(|| panic!("`{name}` has no record")),
        entity.digests,
    )
}

fn digests(source: &str, name: &str) -> Digests {
    decl(source, name).1.expect("digests")
}

#[test]
fn a_function_has_both_digests_and_a_count() {
    let (record, top) = decl(BASE, "top");
    let top = top.unwrap();
    assert_eq!(top.signature.as_ref().unwrap().len(), 32);
    assert_eq!(top.body.as_ref().unwrap().len(), 32);
    assert_ne!(top.signature, top.body);
    assert!(top.body_tokens.unwrap() >= 5);
    assert!(record.container.is_empty());
    assert_eq!(record.parent, None);
}

#[test]
fn whitespace_and_comments_keep_both_digests() {
    let edited = "\
# A comment before.
class Box:
    # A comment in the class.
    def put( self,item,  count = 1 ):  # A trailing comment.

        total = item*count   # Multiply.
        # A comment line.
        return   total



def top( a,b ):
    \"\"\"Add.\"\"\"
    # A comment in the body.
    return a+b


x = 1
";
    for name in ["Box", "put", "top"] {
        let (a, b) = (decl(BASE, name), decl(edited, name));
        assert_eq!(a, b, "{name}");
    }
}

#[test]
fn a_body_edit_changes_only_the_body() {
    let edited = BASE.replace("return a + b", "return a - b");
    let (a, b) = (digests(BASE, "top"), digests(&edited, "top"));
    assert_eq!(a.signature, b.signature);
    assert_ne!(a.body, b.body);
    assert_eq!(a.body_tokens, b.body_tokens);
    // The class holds the edit in its body only when it holds the function.
    let edited = BASE.replace("return total", "return total + 1");
    let (a, b) = (digests(BASE, "put"), digests(&edited, "put"));
    assert_eq!(a.signature, b.signature);
    assert_ne!(a.body, b.body);
    let (a, b) = (digests(BASE, "Box"), digests(&edited, "Box"));
    assert_eq!(a.signature, b.signature);
    assert_ne!(a.body, b.body);
}

#[test]
fn a_parameter_change_changes_only_the_signature_digest() {
    let edited = BASE.replace("def top(a, b)", "def top(a, b, c)");
    let (a, b) = (digests(BASE, "top"), digests(&edited, "top"));
    assert_ne!(a.signature, b.signature);
    assert_eq!(a.body, b.body);
    assert_eq!(a.body_tokens, b.body_tokens);
    let edited = BASE.replace("count=1", "count=2");
    let (a, b) = (digests(BASE, "put"), digests(&edited, "put"));
    assert_ne!(a.signature, b.signature);
    assert_eq!(a.body, b.body);
}

#[test]
fn a_rename_keeps_both_digests() {
    let edited = BASE.replace("def top(", "def summed(");
    assert_eq!(decl(BASE, "top"), decl(&edited, "summed"));
    let edited = BASE.replace("def put(", "def add(");
    assert_eq!(decl(BASE, "put"), decl(&edited, "add"));
}

#[test]
fn a_decorator_is_outside_the_extent() {
    let plain = "def top(a):\n    return a\n";
    let decorated = "@cache\ndef top(a):\n    return a\n";
    assert_eq!(decl(plain, "top"), decl(decorated, "top"));
}

#[test]
fn a_variable_has_a_record_without_digests() {
    let (record, digests) = decl(BASE, "x");
    assert!(record.container.is_empty());
    assert_eq!(digests, None);
}

#[test]
fn a_method_and_its_parameter_carry_the_container_and_the_parent() {
    let all = entities(BASE);
    let put = all["put"].declaration.as_ref().unwrap();
    assert_eq!(put.container, ["Box"]);
    let item = all["item"].declaration.as_ref().unwrap();
    assert_eq!(item.container, ["Box", "put"]);
    assert_eq!(item.parent.as_deref(), Some(all["put"].symbol.as_str()));
    assert_eq!(all["item"].digests, None);
    // A local variable has no record.
    assert!(all["total"].declaration.is_none());
}

#[test]
fn a_parameter_of_a_nested_function_has_no_record() {
    let all = entities("def outer():\n    def inner(p):\n        return p\n    return inner\n");
    assert!(all["outer"].declaration.is_some());
    assert!(all["inner"].declaration.is_none());
    assert!(all["p"].declaration.is_none());
}
