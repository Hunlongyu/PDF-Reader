// Optional artwork export. Regular Cargo builds use the checked-in files.
// npm install --prefix target/logo --no-save @resvg/resvg-js@2.6.2
// node scripts/make-logo.cjs
const fs = require("node:fs");
const path = require("node:path");
const {Resvg} = require(require.resolve("@resvg/resvg-js", {
  paths: [path.resolve(__dirname, "../target/logo")]
}));

const asset = path.resolve(__dirname, "../assets/pdf-reader");
const source = fs.readFileSync(asset + ".svg");
function render(size) {
  return new Resvg(source, {
    fitTo: {mode: "width", value: size},
    font: {loadSystemFonts: false}
  }).render().asPng();
}

// Render each Windows DPI size directly from the master. The ICO directory
// uses a zero dimension to identify the 256-pixel image.
const sizes = [16, 20, 24, 28, 32, 36, 40, 48, 60, 64, 72, 80, 96, 128, 256];
const directory = Buffer.alloc(6 + 16 * sizes.length);
directory.writeUInt16LE(1, 2);
directory.writeUInt16LE(sizes.length, 4);
let offset = directory.length;
const images = sizes.map((size, i) => {
  const png = render(size);
  const entry = 6 + i * 16;
  directory[entry] = directory[entry + 1] = size % 256;
  directory.writeUInt16LE(1, entry + 4);
  directory.writeUInt16LE(32, entry + 6);
  directory.writeUInt32LE(png.length, entry + 8);
  directory.writeUInt32LE(offset, entry + 12);
  offset += png.length;
  return png;
});
fs.writeFileSync(asset + ".ico", Buffer.concat([directory, ...images]));
fs.writeFileSync(asset + "-ui.png", images[sizes.indexOf(128)]);
fs.writeFileSync(asset + ".png", render(1024));
