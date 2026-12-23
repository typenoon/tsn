// tsn-env: TSN2_GC_VERIFY=1 TSN2_GC_OLD_MIN=1M TSN2_GC_NURSERY=96K
// Transfer a row of recent entries into a retained history. Keep two ordinary
// arrays and compare the bulk move with elementary assignments after churn.
export {};
type Item = { ticket: number; n: number };
const size = 8192;
const bulk: (number|Item)[] = new Array(size).fill(0);
const plain: (number|Item)[] = new Array(size).fill(0);
function fill(a: (number|Item)[], r: number) {
  for (let i=0; i<128; ++i) a[4096+i]={ ticket:r*128+i, n:i+1 };
}
function churn(r:number) {
  let total=0;
  for(let i=0;i<1000;i++) {
    const tmp = new Array(48+(i%7)).fill(r+i);
    total+=tmp[2];
  }
  return total;
}
let checksum=churn(0);
for(let r=1;r<=16;r++) {
  fill(bulk,r);
  fill(plain,r);
  const to=17+r*131;
  bulk.copyWithin(to,4096,4224);
  for(let i=0;i<128;i++) plain[to+i]=plain[4096+i];
  for(let i=0;i<128;i++) {
    bulk[4096+i]=0;
    plain[4096+i]=0;
  }
  checksum+=churn(r);
  for (let i=0;i<128;i++) {
    const a=bulk[to+i] as Item, b=plain[to+i] as Item;
    if (a.ticket!==b.ticket || a.n!==b.n || a.n!==i+1 || a.ticket!==r*128+i) throw Error('row');
    checksum+=a.ticket*a.n;
  }
}
console.log("HISTORY_OK",checksum);
