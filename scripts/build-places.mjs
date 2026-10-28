// Builds the offline place data bundled with the app from the GeoNames
// cities dump (CC BY 4.0, https://download.geonames.org/export/dump/).
//
// Usage: node scripts/build-places.mjs path/to/cities1000.txt
//
// Outputs (src-tauri/resources/places/):
// - cities.tsv:    geonameid, name, country code, latitude, longitude, population
// - countries.tsv: country code, then the country name in each app language
import { createReadStream, mkdirSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** App languages: keep in sync with src/i18n.ts. */
const LANGUAGES = ["en", "fr"];
/**
 * Feature codes left out: city sections ("Paris 16 Passy", "Times Square")
 * would hide the city, and historical, abandoned or destroyed places.
 */
const SKIPPED_FEATURES = new Set(["PPLX", "PPLH", "PPLQ", "PPLW", "PPLCH"]);

const input = process.argv[2];
if (!input) {
  console.error("Usage: node scripts/build-places.mjs path/to/cities1000.txt");
  process.exit(1);
}
const outDir = join(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri", "resources", "places");
mkdirSync(outDir, { recursive: true });

const cities = [];
const countryCodes = new Set();
const lines = createInterface({ input: createReadStream(input, "utf8"), crlfDelay: Infinity });
for await (const line of lines) {
  // geonameid, name, asciiname, alternatenames, latitude, longitude, feature class,
  // feature code, country code, cc2, admin1..4, population, …
  const fields = line.split("\t");
  if (fields.length < 15) continue;
  const [id, name, , , latitude, longitude, , featureCode, country] = fields;
  const population = fields[14];
  if (!id || !name || !country || SKIPPED_FEATURES.has(featureCode)) continue;
  const clean = (text) => text.replace(/[\t\r\n]/g, " ");
  // 5 decimals is about 1 m: plenty for naming the nearest city.
  const round = (value) => Number(value).toFixed(5);
  cities.push([id, clean(name), country, round(latitude), round(longitude), population || "0"].join("\t"));
  countryCodes.add(country);
}

const displayNames = LANGUAGES.map((language) => new Intl.DisplayNames([language], { type: "region" }));
const countries = [...countryCodes].sort().map((code) => {
  const names = displayNames.map((names) => {
    try {
      return names.of(code) ?? "";
    } catch {
      return "";
    }
  });
  return [code, ...names].join("\t");
});

writeFileSync(join(outDir, "cities.tsv"), cities.join("\n") + "\n", "utf8");
writeFileSync(join(outDir, "countries.tsv"), countries.join("\n") + "\n", "utf8");
console.log(`${cities.length} cities and ${countries.length} countries written to ${outDir}`);
