import crypto, { getCurves } from "node:crypto";

// The exact list varies by OpenSSL build. Preserve the case of short names and return a fresh array.
const curves = getCurves();
console.log(Array.isArray(curves), curves.length > 0, curves.every(s => typeof s === "string" && s.length > 0));
console.log(curves.includes("prime256v1"), curves.includes("secp384r1"), !curves.includes("PRIME256V1"));
console.log(curves.every((s, i) => i === 0 || curves[i - 1]! < s));
const copy = crypto.getCurves();
curves.length = 0;
console.log(copy !== curves, copy.length > 0, copy.join(",") === getCurves().join(","));
