let big = "";
for (let i = 0; i < 5000; i++) {
  big += "row,val\n";
}
const rows = big
  .trimEnd()
  .split("\n")
  .map((line) => line.split(","));
console.log(rows.length);
