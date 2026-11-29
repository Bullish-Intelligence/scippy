class Box:
    def __init__(self):
        self.value = 0
        self.label = "new"

    @property
    def value(self):
        return self._value

    @value.setter
    def value(self, value):
        self._value = value

    def reset(self):
        self.label = "reset"

def outer():
    def inner():
        return 1
    return inner()

def wrapper():
    return outer()

wrapper = staticmethod(wrapper)
