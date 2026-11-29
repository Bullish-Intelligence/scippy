"""The module doc."""
# Café, snowman ☃, and a face 😀 come before the declarations.
import dataclasses


@dataclasses.dataclass(frozen=True)
class Point:
    """A point."""

    x: int
    y: int

    def norm(self, scale=1):
        """The size of the point."""
        return (self.x + self.y) * scale


def greet(name, *, loud=False):
    """Say hello."""
    return name.upper() if loud else name
