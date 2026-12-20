//! The receiver expressions of a Python document.
//!
//! The core asks for the byte spans of the expressions that denote the receiver of the enclosing
//! method. The rule:
//! - A plain method, a `@classmethod`, and a method with any other decorator have a receiver:
//!   the first parameter. Most decorators wrap instance methods, so a `@property` keeps its
//!   receiver.
//! - A `@staticmethod` has no receiver. Its first parameter is an ordinary parameter.
//! - `super()` inside a method denotes the receiver of that method.
//! - A nested function or lambda that binds the name of the receiver as a parameter hides the
//!   receiver.

use tree_sitter::{Node, Tree};

/// A function or lambda around the current node.
struct Frame<'a> {
    /// The identity of the node that opened the frame.
    owner: usize,
    /// The names that the parameters bind.
    parameters: Vec<&'a str>,
    /// True when the function sits directly in a class body, possibly under decorators.
    method: bool,
    /// The name of the receiver. Only a method with a receiver has one.
    receiver: Option<&'a str>,
}

/// The sorted spans of the receiver expressions of a document.
///
/// A receiver expression is the object of an attribute: a name that denotes the receiver, or a
/// call of `super()` inside a method with a receiver.
pub(crate) fn receiver_spans(tree: &Tree, source: &str) -> Vec<(u32, u32)> {
    let mut spans = Vec::new();
    let mut frames: Vec<Frame> = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "function_definition" | "lambda" => frames.push(frame(node, source)),
            "attribute" => {
                if let Some(object) = node.child_by_field_name("object")
                    && denotes_receiver(object, source, &frames)
                {
                    spans.push((object.start_byte() as u32, object.end_byte() as u32));
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            let node = cursor.node();
            if frames.last().is_some_and(|f| f.owner == node.id()) {
                frames.pop();
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                spans.sort_unstable();
                spans.dedup();
                return spans;
            }
        }
    }
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.start_byte()..node.end_byte()).unwrap_or("")
}

/// True when `object` is a name of the receiver, or a call of `super()` in a method with one.
fn denotes_receiver(object: Node, source: &str, frames: &[Frame]) -> bool {
    match object.kind() {
        "identifier" => {
            let name = text(object, source);
            // The innermost function that binds the name decides.
            frames
                .iter()
                .rev()
                .find(|f| f.parameters.contains(&name))
                .is_some_and(|f| f.receiver == Some(name))
        }
        "call" => {
            let is_super = object
                .child_by_field_name("function")
                .is_some_and(|f| f.kind() == "identifier" && text(f, source) == "super");
            is_super
                && frames
                    .iter()
                    .rev()
                    .find(|f| f.method)
                    .is_some_and(|f| f.receiver.is_some())
        }
        _ => false,
    }
}

fn frame<'a>(function: Node, source: &'a str) -> Frame<'a> {
    let parameters_node = function.child_by_field_name("parameters");
    let parameters: Vec<&str> = parameters_node
        .map(|p| {
            let mut cursor = p.walk();
            p.named_children(&mut cursor)
                .filter_map(|n| parameter_name(n))
                .map(|n| text(n, source))
                .collect()
        })
        .unwrap_or_default();
    let method = function.kind() == "function_definition" && is_method(function);
    let receiver = if method && !is_static(function, source) {
        parameters_node
            .and_then(|p| p.named_child(0))
            .and_then(|first| match first.kind() {
                // A starred first parameter collects arguments. It is no receiver.
                "list_splat_pattern" | "dictionary_splat_pattern" => None,
                "typed_parameter" => first.named_child(0).filter(|n| n.kind() == "identifier"),
                _ => parameter_name(first),
            })
            .map(|n| text(n, source))
    } else {
        None
    };
    Frame {
        owner: function.id(),
        parameters,
        method,
        receiver,
    }
}

/// The identifier that a parameter binds.
fn parameter_name(parameter: Node) -> Option<Node> {
    match parameter.kind() {
        "identifier" => Some(parameter),
        "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => {
            parameter.named_child(0).and_then(|n| match n.kind() {
                "identifier" => Some(n),
                _ => parameter_name(n),
            })
        }
        "default_parameter" | "typed_default_parameter" => parameter
            .child_by_field_name("name")
            .filter(|n| n.kind() == "identifier"),
        _ => None,
    }
}

/// True when the function sits directly in a class body, possibly under decorators.
fn is_method(function: Node) -> bool {
    let mut parent = function.parent();
    if parent.is_some_and(|p| p.kind() == "decorated_definition") {
        parent = parent.and_then(|p| p.parent());
    }
    parent
        .filter(|p| p.kind() == "block")
        .and_then(|b| b.parent())
        .is_some_and(|c| c.kind() == "class_definition")
}

/// True when a decorator of the function is `@staticmethod`.
fn is_static(function: Node, source: &str) -> bool {
    let Some(decorated) = function
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
    else {
        return false;
    };
    let mut cursor = decorated.walk();
    decorated
        .children(&mut cursor)
        .filter(|c| c.kind() == "decorator")
        .any(|d| {
            let mut cursor = d.walk();
            // A comment after the decorator is a child of it. It is no expression.
            d.named_children(&mut cursor)
                .find(|n| n.kind() != "comment")
                .is_some_and(|expression| names_static(expression, source))
        })
}

/// True when the expression of a decorator is `staticmethod` or `builtins.staticmethod`, with
/// or without parentheses around it.
fn names_static(expression: Node, source: &str) -> bool {
    match expression.kind() {
        "identifier" => text(expression, source) == "staticmethod",
        "attribute" => {
            let named = |field: &str, name: &str| {
                expression
                    .child_by_field_name(field)
                    .is_some_and(|n| n.kind() == "identifier" && text(n, source) == name)
            };
            named("object", "builtins") && named("attribute", "staticmethod")
        }
        "parenthesized_expression" => expression
            .named_child(0)
            .is_some_and(|inner| names_static(inner, source)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::receiver_spans;

    fn receivers(source: &str) -> Vec<&str> {
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_python::LANGUAGE.into())
            .unwrap();
        let tree = parser.parse(source, None).unwrap();
        receiver_spans(&tree, source)
            .into_iter()
            .map(|(start, end)| &source[start as usize..end as usize])
            .collect()
    }

    #[test]
    fn a_lambda_that_binds_the_receiver_name_hides_the_receiver() {
        let source = "class A:\n    def m(o):\n        return lambda o: o.x, o.y\n";
        // Only the `o` of `o.y` is a receiver.
        let found = receivers(source);
        assert_eq!(found, ["o"]);
    }

    #[test]
    fn a_static_method_and_a_starred_first_parameter_have_no_receiver() {
        let source = "class A:\n    @staticmethod\n    def s(o):\n        return o.x\n    def t(*o):\n        return o.x\n";
        assert!(receivers(source).is_empty());
    }

    #[test]
    fn a_static_method_is_found_through_a_comment_a_module_prefix_and_parentheses() {
        for decorator in [
            "@staticmethod  # a comment",
            "@builtins.staticmethod",
            "@builtins.staticmethod  # a comment",
            "@(staticmethod)",
            "@ staticmethod",
        ] {
            let source = format!("class A:\n    {decorator}\n    def s(o):\n        return o.x\n");
            assert!(receivers(&source).is_empty(), "{decorator}");
        }
    }

    #[test]
    fn another_decorator_keeps_the_receiver() {
        for decorator in [
            "@staticmethod_like",
            "@other.staticmethod",
            "@builtins.staticmethod2",
            "@staticmethod()",
            "@property  # staticmethod",
        ] {
            let source = format!("class A:\n    {decorator}\n    def s(o):\n        return o.x\n");
            assert_eq!(receivers(&source), ["o"], "{decorator}");
        }
    }

    #[test]
    fn super_is_a_receiver_only_inside_a_method_with_a_receiver() {
        let source = "def f():\n    return super().x\nclass A:\n    def m(self):\n        return super().x\n";
        assert_eq!(receivers(source), ["super()"]);
    }
}
