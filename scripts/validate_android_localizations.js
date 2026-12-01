#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Validates the Android localization contract across all 9 locales and all string resource files.

const fs = require("fs");
const path = require("path");

const root = path.resolve(__dirname, "..");
const resources = path.join(root, "apps/android", "app", "src", "main", "res");
const REQUIRED_LOCALES = [
  "values",
  "values-de",
  "values-es",
  "values-fr",
  "values-ja",
  "values-ko",
  "values-ru",
  "values-zh",
  "values-zh-rTW",
];

const NON_STRING_FILES = new Set(["colors.xml", "themes.xml"]);

const existingLocales = new Set(
  fs
    .readdirSync(resources, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name),
);

const missingLocales = REQUIRED_LOCALES.filter((dir) => !existingLocales.has(dir));
if (missingLocales.length > 0) {
  console.error(`Missing required Android locale directories: ${missingLocales.join(", ")}`);
  process.exit(1);
}

const localeDirectories = [...REQUIRED_LOCALES].sort();

function decodeXml(value) {
  return value
    .replace(/<xliff:g\b[^>]*>([\s\S]*?)<\/xliff:g>/g, "$1")
    .replace(/<[^>]+>/g, "")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&")
    .trim();
}

function listStringFiles(directory) {
  return fs
    .readdirSync(path.join(resources, directory))
    .filter((file) => file.endsWith(".xml") && !NON_STRING_FILES.has(file))
    .sort();
}

function loadStringsFromFile(file) {
  if (!fs.existsSync(file)) throw new Error(`Missing ${file}`);
  const xml = fs.readFileSync(file, "utf8");
  const values = new Map();
  const stringPattern = /<string\s+name="([^"]+)"[^>]*>([\s\S]*?)<\/string>/g;
  for (const match of xml.matchAll(stringPattern)) {
    values.set(`string:${match[1]}`, decodeXml(match[2]));
  }
  const pluralsPattern = /<plurals\s+name="([^"]+)"[^>]*>([\s\S]*?)<\/plurals>/g;
  for (const match of xml.matchAll(pluralsPattern)) {
    const itemPattern = /<item\s+quantity="([^"]+)"[^>]*>([\s\S]*?)<\/item>/g;
    const items = [];
    for (const item of match[2].matchAll(itemPattern)) {
      items.push(decodeXml(item[2]));
    }
    values.set(`plurals:${match[1]}`, items);
  }
  return values;
}

function placeholders(value) {
  return [...value.matchAll(/%(?:\d+\$)?[a-zA-Z]/g)].map((match) => match[0]).sort();
}

const sourceFiles = listStringFiles("values");
if (sourceFiles.length === 0) throw new Error("No string XML files found in values/");

const failures = [];
let totalKeys = 0;

for (const fileName of sourceFiles) {
  const sourceCatalog = loadStringsFromFile(path.join(resources, "values", fileName));
  totalKeys += sourceCatalog.size;

  for (const directory of localeDirectories) {
    const filePath = path.join(resources, directory, fileName);
    if (!fs.existsSync(filePath)) {
      failures.push(`${directory}: missing ${fileName}`);
      continue;
    }
    const catalog = loadStringsFromFile(filePath);
    for (const [key, sourceValue] of sourceCatalog) {
      if (!catalog.has(key)) {
        failures.push(`${directory}/${fileName}: missing ${key}`);
        continue;
      }
      const value = catalog.get(key);
      if (Array.isArray(sourceValue)) {
        if (!Array.isArray(value) || value.length === 0 || value.some((v) => !v)) {
          failures.push(`${directory}/${fileName}: empty plurals ${key}`);
          continue;
        }
        const expectedPh = JSON.stringify(placeholders(sourceValue[0]));
        for (const itemVal of value) {
          if (JSON.stringify(placeholders(itemVal)) !== expectedPh) {
            failures.push(`${directory}/${fileName}: placeholder mismatch for ${key}`);
          }
        }
      } else {
        if (!value) {
          failures.push(`${directory}/${fileName}: empty ${key}`);
          continue;
        }
        if (JSON.stringify(placeholders(value)) !== JSON.stringify(placeholders(sourceValue))) {
          failures.push(`${directory}/${fileName}: placeholder mismatch for ${key}`);
        }
      }
    }
    for (const key of catalog.keys()) {
      if (!sourceCatalog.has(key)) {
        failures.push(`${directory}/${fileName}: unexpected ${key}`);
      }
    }
  }
}

if (failures.length > 0) {
  console.error(failures.join("\n"));
  process.exit(1);
}

console.log(
  `Android localization validation passed: ${totalKeys} keys across ${sourceFiles.length} XML files, ${localeDirectories.length} locales (${localeDirectories.join(", ")})`,
);
