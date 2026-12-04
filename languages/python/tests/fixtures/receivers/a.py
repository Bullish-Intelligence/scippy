class Base:
    x: int = 1


class Child(Base):
    x: int = 2

    # The R01 case. A static method has no receiver.
    @staticmethod
    def read(value: Base):
        return value.x

    # A method with a receiver. The first parameter has any name.
    def instance(inst):
        return inst.x

    @classmethod
    def klass(kls):
        return kls.x

    @staticmethod
    def static(stat: Base):
        return stat.x

    @property
    def prop(prp):
        return prp.x

    def nested_hides(o1):
        def inner(o1: Base):
            return o1.x

        return inner

    def nested_keeps(o2):
        def inner():
            return o2.x

        return inner


class Left:
    x: int = 1


class Right:
    x: int = 2


class Both(Right, Left):
    def own(self):
        return self.x

    def parent(self):
        return super().x

    @staticmethod
    def no_super():
        return super().x
