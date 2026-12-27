"""The union check of the gate for a Scippy index.

Scippy writes several occurrences at one range, one for each member of a union: the object has one
of several types, and each symbol is the member of one of them. So every symbol is a member of a
class, no two symbols have one owner, and all have one name. The number of the classes does not
matter, and two of them can be related.
"""
import re

# The last descriptor of a symbol: a method `name().`, a term `name.`, or a type `name#`.
_LAST = re.compile(r"(?:`[^`]+`|[A-Za-z_0-9]+)(?:\(\)\.|\.|#)$")


def owner_of(sym):
    """Return the symbol of the class that owns a method or an attribute symbol, or None.

    `scippy python p . m/C#f().` and `scippy python p . m/C#x.` have the owner `...m/C#`.
    A class, a module-level name, a local symbol, and a parameter have no owner.
    """
    if sym.startswith("local ") or not (sym.endswith(".")):
        return None
    m = _LAST.search(sym)
    if not m:
        return None
    rest = sym[: m.start()]
    if not rest.endswith("#"):
        return None
    return rest


def set_problem(symbols):
    """Return the reason that the symbols at one range are not a union, or None."""
    owners, names = set(), set()
    for s in symbols:
        o = owner_of(s)
        if o is None:
            return "not a member of a class: %s" % s
        if o in owners:
            return "two symbols have one owner: %s" % o
        owners.add(o)
        names.add(s[len(o):].rstrip("().").strip("`"))
    if len(names) > 1:
        return "members with several names: %s" % ", ".join(sorted(names))
    return None
