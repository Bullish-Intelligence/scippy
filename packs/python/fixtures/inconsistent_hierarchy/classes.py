class X:
    def m(self):
        return 1


class Y(X):
    def m(self):
        return 2


# Python raises a TypeError for `Z(X, Y)`: `X` stands before its subclass `Y`.
class Z(X, Y):
    def run(self):
        return self.m()


class Fine(Y):
    def run(self):
        return self.m()


class P:
    pass
