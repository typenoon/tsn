// An F-bounded generic constraint (@noble/curves's CurvePoint<F, P extends CurvePoint<F, P>>), used in the extends clause of a distributive conditional type
interface CurvePoint<F, P extends CurvePoint<F, P>> { readonly x: F; add(p: P): P; }
type P_F<P extends CurvePoint<any, P>> = P extends CurvePoint<infer F, infer _Self> ? F : never;
class Pt implements CurvePoint<number, Pt> {
  readonly x: number;
  constructor(x: number) { this.x = x; }
  add(p: Pt): Pt { return new Pt(this.x + p.x); }
}
function sum<P extends CurvePoint<any, P>>(a: P, b: P): P { return a.add(b); }
const f: P_F<Pt> = 5;
console.log(sum(new Pt(2), new Pt(3)).x, f);
