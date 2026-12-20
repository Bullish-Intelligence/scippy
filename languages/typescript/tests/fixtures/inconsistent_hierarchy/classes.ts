export class X {
  m(): number {
    return 1;
  }
}

export interface Y extends X {
  m(): number;
}

// `Y` extends `X`, but the header names `X` first. No order puts `X` before `Y` and keeps the
// order of `Y`. The TypeScript pack keeps the depth-first order for such a class.
export class Z extends X implements Y {
  run(): number {
    return this.m();
  }
}

export class Fine extends X {
  run(): number {
    return this.m();
  }
}
