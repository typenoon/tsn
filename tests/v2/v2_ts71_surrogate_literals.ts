// Compare UTF-16 units with Node. The three noncharacters are real input,
// even though tsrs also uses this sequence to encode a lone high surrogate.
const marker = "﷐﷠﷠";
const high = String.fromCharCode(0xd800);
const low = String.fromCharCode(0xdc00);
console.log("\ud800" === high, "\udc00" === low, "\ud83d\ude00" === "😀");
console.log(marker.length, marker.charCodeAt(0), marker.charCodeAt(1), marker.charCodeAt(2));
console.log(marker === "\ufdd0\ufde0\ufde0", marker === high);
console.log(JSON.stringify(`\ud800${42}\udc00`), `\ud800${low}` === "𐀀");

const keys: Record<string, number> = { "\ud800": 1, "\udc00": 2, "\ufdd0\ufde0\ufde0": 3 };
console.log(keys[high], keys[low], keys[marker], Object.keys(keys).length);

const names = { "\ud800": () => 1, "﷐﷠﷠": () => 2 };
console.log(names["\ud800"].name === high, names["﷐﷠﷠"].name === marker);
console.log(String.raw`﷐﷠﷠` === marker, String.raw`﷐﷠﷠${42}` === marker + "42");
console.log(new RegExp("\ud800").test(high), /﷐﷠﷠/.test(marker), /﷐﷠﷠/.test(high));
