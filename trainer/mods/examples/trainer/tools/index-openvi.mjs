// Node.js 22+. The inputs are a local OpenVI work/index directory and its packs.rpf.
// Contains only names and IDs. Wardrobe schema from SixNG (GPL-3.0), wardrobe.rs and meta7a.rs.
import { open, readFile, stat, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { gunzipSync, inflateSync } from 'node:zlib';

const [indexDir, packsPath] = process.argv.slice(2);
if (!indexDir || !packsPath) throw new Error('Usage: node index-openvi.mjs <OpenVI work/index> <packs.rpf>');
const index = async (name) => JSON.parse(await readFile(resolve(indexDir, name), 'utf8'));
const [{ names }, { by_model: models }, archive, textureIndex] = await Promise.all([
    index('ped_model_names.json'),
    index('ped_models.json'),
    index('packs.json'),
    readFile(resolve(indexDir, 'texture_users.jsonl.gz')),
]);
if ((await stat(packsPath)).size !== archive.size) throw new Error('Archive size differs from the OpenVI index');

const catalog = await readFile(new URL('../src/menyoo_data.rs', import.meta.url), 'utf8');
const knownModels = new Map([...catalog.matchAll(/^\s*\(0x([0-9a-f]{16}),\s*([0-2]),\s*"([^"]+)"/gim)]
    .map(([, id, type, label]) => [BigInt('0x' + id), { type: Number(type), label }]));
const low = (n) => BigInt.asUintN(64, n);
const rot = (n, bits) => low((n << bits) | (n >> (64n - bits)));
function mix(n) {
    n = low((n ^ (n >> 33n)) * 0xff51afd7ed558ccdn);
    n = low((n ^ (n >> 33n)) * 0xc4ceb9fe1a85ec53n);
    return n ^ (n >> 33n);
}

// MurmurHash3 x64_128 (seed 0), low 64 bits, for game models and drawable GUIDs.
function modelId(name) {
    const bytes = Buffer.from(name.toLowerCase());
    const first = 0x87c37b91114253d5n;
    const second = 0x4cf5ad432745937fn;
    let a = 0n;
    let b = 0n;
    let i = 0;
    for (; i + 16 <= bytes.length; i += 16) {
        a ^= low(rot(low(bytes.readBigUInt64LE(i) * first), 31n) * second);
        a = low((rot(a, 27n) + b) * 5n + 0x52dce729n);
        b ^= low(rot(low(bytes.readBigUInt64LE(i + 8) * second), 33n) * first);
        b = low((rot(b, 31n) + a) * 5n + 0x38495ab5n);
    }
    const tail = Buffer.alloc(16);
    bytes.copy(tail, 0, i);
    b ^= low(rot(low(tail.readBigUInt64LE(8) * second), 33n) * first);
    a ^= low(rot(low(tail.readBigUInt64LE() * first), 31n) * second);
    const len = BigInt(bytes.length);
    a = low((a ^ len) + (b ^ len));
    b = low((b ^ len) + a);
    return low(mix(a) + mix(b));
}

function joaat(name, fold = true) {
    let hash = 0;
    for (const byte of Buffer.from(fold ? name.toLowerCase() : name)) {
        hash = (hash + byte) >>> 0;
        hash = (hash + (hash << 10)) >>> 0;
        hash ^= hash >>> 6;
    }
    hash = (hash + (hash << 3)) >>> 0;
    hash ^= hash >>> 11;
    return (hash + (hash << 15)) >>> 0;
}

const entries = new Map(archive.entries.map((entry) => [entry.off, entry]));
const drawables = new Map();
for (const { rtype, name } of archive.entries) {
    if (rtype === 'dr' && name) drawables.set(modelId(name), name.toLowerCase());
}
const materials = [];
const textures = new Map();
const placeholder = 0x5d7a3a87cc19967dn;
for (const line of gunzipSync(textureIndex).toString().split('\n')) {
    if (!line) continue;
    const row = JSON.parse(line);
    if (row.m) {
        materials.push([...new Set(row.m[1].map(([, id]) => BigInt('0x' + id)))]);
    } else if (row.name && row.id?.startsWith('packs.rpf@')) {
        for (const material of row.mats) {
            for (const texture of materials[material]) {
                if (!texture || texture === placeholder) continue;
                if (!textures.has(texture)) textures.set(texture, new Set());
                textures.get(texture).add(row.name.toLowerCase());
            }
        }
    }
}

const itemType = 0xf795e8ba;
const variationType = 0xa9d57751;
const stateType = 0x37e52277;
const assetType = 0x147fdab5;
const itemId = 0x65121749;
const categoryId = joaat('Category', false);
const defaultState = 0x44e21c90;
const sexes = new Map();
for (const [, hash, , sex] of catalog.matchAll(/^\s*\(0x([0-9a-f]{8}),\s*0x([0-9a-f]{8}),\s*\d+,\s*([012]),\s*"/gim)) {
    const id = Number.parseInt(hash, 16);
    sexes.set(id, (sexes.get(id) ?? 0) | ([1, 2, 3][Number(sex)]));
}
function meshSex(name) {
    const body = name.match(/(?:^|_)([mf])[rbcoki0]\d(?:_|$)/);
    return body?.[1] === 'm' ? 1 : body?.[1] === 'f' ? 2 : 0;
}

function parseMeta(data) {
    if (data.toString('ascii', 0x10, 0x15) !== '0DRPz') throw new Error('Expected wardrobe metadata');
    const structs = new Map();
    const blocks = [];
    const u32 = (i) => data.readUInt32LE(i);
    const u16 = (i) => data.readUInt16LE(i);
    const u64 = (i) => data.readBigUInt64LE(i);
    const sys = (i) => u32(i) - 0x50000000;
    const table = sys(0x28);
    for (let i = 0; i < u16(0x48); i += 1) {
        const row = table + 32 * i;
        const members = sys(row + 16);
        const fields = new Map();
        for (let j = 0; j < u16(row + 30); j += 1) {
            const field = members + 16 * j;
            fields.set(u32(field), u32(field + 4));
        }
        structs.set(u32(row), { size: u32(row + 24), fields });
    }
    const instances = sys(0x38);
    for (let i = 0; i < u16(0x4c); i += 1) {
        const row = instances + 16 * i;
        blocks.push({ type: u32(row), size: u32(row + 4), start: sys(row + 8) });
    }
    const offset = (type, field) => structs.get(type)?.fields.get(field);
    const repeat = (count, step, start) => Array.from({ length: count }, (_, i) => start + i * step);
    function pool(ptr, count, stride, expectedType) {
        const block = blocks[Number(ptr & 0xfffn) - 1];
        const delta = Number(ptr >> 20n);
        if (!block || (expectedType !== undefined && block.type !== expectedType) || count * stride + delta > block.size
            || block.start < 0 || block.start + block.size > data.length) return [];
        return repeat(count, stride, block.start + delta);
    }
    return {
        blocks,
        read32(type, row, field) {
            const fieldOffset = offset(type, field);
            return fieldOffset === undefined ? 0 : u32(row + fieldOffset);
        },
        read64(type, row, field) {
            const fieldOffset = offset(type, field);
            return fieldOffset === undefined ? 0n : u64(row + fieldOffset);
        },
        nested(type, row, field) {
            return row + offset(type, field);
        },
        records(type) {
            const step = structs.get(type)?.size;
            if (!step) return [];
            return blocks.filter((b) => b.type === type && b.start >= 0 && b.start + b.size <= data.length)
                .flatMap((b) => repeat(Math.floor(b.size / step), step, b.start));
        },
        array(type, row, field, elementType) {
            const fieldOffset = offset(type, field);
            const step = structs.get(elementType)?.size;
            if (fieldOffset === undefined || !step) return [];
            const at = row + fieldOffset;
            return pool(u64(at + 8), u32(at), step, elementType);
        },
        list32(type, row, field) {
            const at = row + offset(type, field);
            return Number.isFinite(at) ? pool(u64(at + 8), u32(at), 4).map(u32) : [];
        },
        tags(type, row) {
            const field = offset(type, 0x12f85293);
            if (field === undefined) return new Map();
            const at = row + field;
            const ptr = u64(at + 8);
            const block = blocks[Number(ptr & 0xfffn) - 1];
            // Map entries contain a 32-bit key and a count-first array of 32-bit tag values.
            if (structs.get(block?.type)?.size !== 24) return new Map();
            return new Map(pool(ptr, u16(at + 16), 24).map((entry) => {
                const value = pool(u64(entry + 16), u32(entry + 8), 4)[0];
                return [u32(entry), value === undefined ? 0 : u32(value)];
            }));
        },
    };
}

const noTexture = (id) => id === placeholder ? 0n : id;
function matchingDrawable(guid, albedo, normal) {
    if (drawables.has(guid)) return drawables.get(guid);
    if (!albedo || !normal) return '';
    const hits = [...(textures.get(albedo) ?? [])].filter((name) => textures.get(normal)?.has(name));
    return hits.length === 1 ? hits[0] : '';
}

function wardrobe(data) {
    const meta = parseMeta(data);
    const items = new Map();
    for (const row of meta.records(itemType)) {
        const read = (field) => meta.read32(itemType, row, field);
        const states = new Map();
        for (const s of meta.array(itemType, row, 0xebacf18c, stateType)) {
            const id = meta.read32(stateType, s, 0x3eaddcd7);
            const asset = meta.nested(stateType, s, 0xe7cb9e1b);
            const readAsset = (field) => meta.read64(assetType, asset, field);
            states.set(id, {
                guid: readAsset(0x41acf8eb),
                albedo: noTexture(readAsset(0xead733fc)),
                normal: noTexture(readAsset(0xd689b17f)),
            });
        }
        const id = read(itemId);
        items.set(id, { id, parent: read(0x080eec39), slot: read(categoryId), preset: read(0xe13ebaf8), states, tags: meta.tags(itemType, row) });
    }
    const variations = new Map();
    const linkType = 0x67e54cb2;
    for (const row of meta.records(variationType)) {
        variations.set(meta.read32(variationType, row, itemId), meta.array(variationType, row, 0xfb5bb20d, linkType)
            .map((link) => [meta.read32(linkType, link, itemId), meta.read32(linkType, link, 0x3eaddcd7) || defaultState]));
    }
    const parts = [];
    for (const [id, item] of items) {
        if (!id) continue;
        const chain = [];
        for (let next = item; next && !chain.includes(next); next = items.get(next.parent)) chain.push(next);
        const slot = chain.find((value) => value.slot)?.slot ?? 0;
        const states = chain.find((value) => value.states.size)?.states ?? new Map([[defaultState, null]]);
        const preset = chain.find((value) => value.preset)?.preset ?? 0;
        for (const state of states.keys()) {
            if (!state) continue;
            const assets = chain.map((value) => value.states.get(state) ?? value.states.get(defaultState)).filter(Boolean);
            const guid = assets.find((asset) => asset.guid)?.guid ?? 0n;
            const skin = assets.find((asset) => asset.albedo || asset.normal);
            const albedo = skin?.albedo ?? 0n;
            const normal = skin?.normal ?? 0n;
            if (!guid && !albedo && !normal && !slot && !preset) continue;
            const tag = (key) => chain.find((item) => item.tags.get(key))?.tags.get(key) ?? 0;
            const color = tag(0xe60617ae);
            const style = tag(0xa9473ab4);
            // A colour variant points to its base garment. Keep it in the same menu row only
            // when the parent and child use the same slot and actually name the same mesh.
            const family = guid ? (chain.findLast((p) => p.slot === slot && [...p.states.values()].some((s) => s.guid === guid))?.id ?? id) : id;
            parts.push({ id, state, slot, preset, guid, albedo, normal, drawable: matchingDrawable(guid, albedo, normal), color, style, family });
        }
    }
    parts.sort((a, b) => a.id - b.id || a.state - b.state);
    return { parts, variations, itemIds: new Set(items.keys()) };
}

const strings = [Buffer.from([0])];
const offsets = new Map([['', 0]]);
let stringSize = 1;
function stringOffset(s) {
    if (!offsets.has(s)) {
        offsets.set(s, stringSize);
        const bytes = Buffer.from(s + '\0');
        strings.push(bytes);
        stringSize += bytes.length;
    }
    return offsets.get(s);
}

const modelRows = [];
const partRows = [];
const lookRows = [];
const lookItemRows = [];
const info = Object.entries(names).flatMap(([hash, name]) => {
    const id = modelId(name);
    const model = models[hash];
    return knownModels.has(id) && joaat(name) === Number(hash) && model ? [{ id, name, model }] : [];
}).sort((a, b) => a.id < b.id ? -1 : Number(a.id > b.id));
const byResource = new Map();
for (const { id, name, model } of info) {
    if (!byResource.has(model.resource)) byResource.set(model.resource, []);
    byResource.get(model.resource).push({ id, name });
}
const animal = (name) => /^cr[abfimrs]_/i.test(name);
function modelFit(id, name, parts) {
    const known = knownModels.get(id);
    if (known.type === 0 || animal(name)) return 0x80;
    if (name === 'player_story000_01' || /\(M(?:[,)])/.test(known.label)) return 1;
    if (name === 'player_story000_00' || /\(F(?:[,)])/.test(known.label)) return 2;
    const heads = parts.filter((part) => part.slot === 0x378ad10c);
    const skins = parts.filter(({ drawable }) => /^(hand|feet)_[mf][rbcoki0]\d_.*_nude/.test(drawable));
    for (const records of [heads, skins]) {
        const sex = records.reduce((bits, part) => bits | meshSex(part.drawable), 0);
        if (sex === 1 || sex === 2) return sex;
    }
    return 0;
}
const packs = await open(packsPath, 'r');
const parsed = new Map();
const global = new Map();
let scanned = 0;

function flattenLook(variation, variations, partsById) {
    const seen = new Set();
    const chosen = new Map();
    function visit(id) {
        if (seen.has(id)) return;
        seen.add(id);
        for (const [item, variant] of variations.get(id) ?? []) {
            if (partsById.has(item)) {
                if (!chosen.has(item)) chosen.set(item, variant);
            } else {
                visit(item);
            }
        }
    }
    visit(variation);
    return chosen;
}

try {
    const resources = [...new Set(Object.values(models).map(({ resource }) => resource))].sort((a, b) => a - b);
    for (const resource of resources) {
        const entry = entries.get(resource);
        if (!entry) {
            if (resource) throw new Error('Wardrobe entry missing at ' + resource);
            continue;
        }
        const streams = [];
        for (const [offset, compressed, uncompressed] of entry.streams) {
            const bytes = Buffer.alloc(compressed);
            if ((await packs.read(bytes, 0, compressed, offset)).bytesRead !== compressed) throw new Error('Truncated stream at ' + resource);
            const data = inflateSync(bytes, { maxOutputLength: uncompressed });
            if (data.length !== uncompressed) throw new Error('Unexpected stream length at ' + resource);
            streams.push(data);
        }
        const result = wardrobe(Buffer.concat(streams));
        scanned += 1;
        const owners = byResource.get(resource) ?? [];
        if (owners.length) {
            parsed.set(entry.off, result);
        }
        const humanoid = owners.find(({ name }) => !animal(name));
        const namedParts = result.parts.filter(({ drawable }) => drawable);
        if (!humanoid && (owners.length || (namedParts.length && namedParts.every(({ drawable }) => animal(drawable))))) continue;
        const fit = namedParts.reduce((flag, { drawable }) => flag | meshSex(drawable), 0);
        for (const part of result.parts) {
            if (animal(part.drawable) || part.drawable.endsWith('_fp') || part.drawable.includes('_fp_')) continue;
            const key = part.id + ':' + part.state;
            const sex = sexes.get(part.id) ?? (meshSex(part.drawable) || fit);
            const source = humanoid?.id ?? 0n;
            const current = global.get(key);
            if (!current) {
                global.set(key, { ...part, sex, source });
            } else {
                current.sex |= sex;
                if (!current.source) current.source = source;
                if (!current.drawable) current.drawable = part.drawable;
                if (!current.slot) current.slot = part.slot;
                if (!current.color) current.color = part.color;
                if (!current.style) current.style = part.style;
            }
        }
    }
    for (const { id, name, model } of info) {
        const result = parsed.get(model.resource);
        if (!result) continue;
        const { parts, variations, itemIds } = result;
        const row = Buffer.alloc(28);
        row.writeBigUInt64LE(id);
        row.writeUInt32LE(stringOffset(name), 8);
        row.writeUInt32LE(partRows.length, 12);
        row.writeUInt32LE(parts.length, 16);
        const looks = model.outfits.filter(([outfit]) => variations.has(outfit));
        row.writeUInt16LE(looks.length, 20);
        row.writeUInt8(modelFit(id, name, parts), 22);
        row.writeUInt32LE(lookRows.length, 24);
        modelRows.push(row);
        for (const [look, kind] of looks) {
            const items = flattenLook(look, variations, itemIds);
            const header = Buffer.alloc(12);
            header.writeUInt32LE(lookItemRows.length);
            header.writeUInt32LE(items.size, 4);
            header.writeUInt32LE(kind, 8);
            lookRows.push(header);
            for (const [item, variant] of items) {
                const bytes = Buffer.alloc(8);
                bytes.writeUInt32LE(item);
                bytes.writeUInt32LE(variant, 4);
                lookItemRows.push(bytes);
            }
        }
        for (const part of parts) {
            const bytes = Buffer.alloc(44);
            bytes.writeUInt32LE(part.id);
            bytes.writeUInt32LE(part.state, 4);
            bytes.writeUInt32LE(part.slot, 8);
            bytes.writeUInt32LE(part.preset, 12);
            bytes.writeUInt32LE(stringOffset(part.drawable), 16);
            bytes.writeBigUInt64LE(part.guid, 20);
            bytes.writeBigUInt64LE(part.albedo, 28);
            bytes.writeBigUInt64LE(part.normal, 36);
            partRows.push(bytes);
        }
    }
} finally {
    await packs.close();
}
if (!modelRows.length || !partRows.length) throw new Error('No verified models or wardrobe records');
const garmentRows = [];
for (const piece of [...global.values()].sort((a, b) => a.id - b.id || a.state - b.state)) {
    const row = Buffer.alloc(40);
    row.writeUInt32LE(piece.id);
    row.writeUInt32LE(piece.state, 4);
    row.writeUInt32LE(piece.slot, 8);
    row.writeUInt32LE(stringOffset(piece.drawable), 12);
    row.writeUInt32LE(piece.color, 16);
    row.writeUInt32LE(piece.style, 20);
    row.writeUInt8(piece.sex, 24);
    row.writeBigUInt64LE(piece.source, 28);
    row.writeUInt32LE(piece.family, 36);
    garmentRows.push(row);
}
await Promise.all([
    writeFile(new URL('../src/openvi-models.bin', import.meta.url), Buffer.concat(modelRows)),
    writeFile(new URL('../src/openvi-parts.bin', import.meta.url), Buffer.concat(partRows)),
    writeFile(new URL('../src/openvi-strings.bin', import.meta.url), Buffer.concat(strings)),
    writeFile(new URL('../src/openvi-wardrobe.bin', import.meta.url), Buffer.concat(garmentRows)),
    writeFile(new URL('../src/openvi-looks.bin', import.meta.url), Buffer.concat(lookRows)),
    writeFile(new URL('../src/openvi-look-items.bin', import.meta.url), Buffer.concat(lookItemRows)),
]);
console.log('Indexed %d archives, %d named models, %d archived outfits, and %d distinct wardrobe item states',
    scanned, modelRows.length, lookRows.length, garmentRows.length);


// Vehicle option records from the same OpenVI index. Joined to vehicle parts by exact item ID,
// with the live vehicle's own allowed set controlling which parts can be selected.
const baseNames = new Map();
for (const name of drawables.values()) {
    const base = name.replace(/_hi$/, '');
    for (const candidate of [base, base.replace(/_(?:lf|rf|lr|rr)(?=_|$)/, '')]) {
        baseNames.set(joaat(candidate), candidate);
    }
}
const vehicleMods = new Map();
const textTables = [];
const textLabels = new Map();
const labels = ["displayName", "displayLabel", "textLabel", "uiName", "label", "gameName", "locName"]
    .map(name => joaat(name, false));
const textMap = 0x101;
const textRefs = 0xa8478889;
const textBlob = 0x10;

function collectText(data, blocks, wanted) {
    const map = blocks.find(block => block.type === textMap);
    const refs = blocks.find(block => block.type === textRefs);
    if (!map || !refs || !blocks.some(block => block.type === textBlob)) return;
    const valid = block => block.start >= 0 && block.start + block.size <= data.length;
    if (!valid(map) || !valid(refs)) return;
    for (let at = map.start; at + 16 <= map.start + map.size; at += 16) {
        const id = data.readUInt32LE(at);
        if (!wanted.has(id) || textLabels.has(id) || data.readUInt32LE(at + 4) !== 0) continue;
        const packed = data.readBigUInt64LE(at + 8);
        if ((packed & 0xffffffn) !== 1n) continue;
        const index = Number(packed >> 24n);
        if (index >= refs.size / 16) continue;
        const ptr = data.readBigUInt64LE(refs.start + 16 * index + 8);
        const blob = blocks[Number(ptr & 0xfffffn) - 1];
        const offset = Number(ptr >> 20n);
        if (blob?.type !== textBlob || !valid(blob) || offset >= blob.size) continue;
        const end = data.indexOf(0, blob.start + offset);
        if (end < 0 || end >= blob.start + blob.size) continue;
        const text = data.toString('utf8', blob.start + offset, end).replace(/~[^~]*~/g, ' ').trim();
        if (text && text.length <= 100 && !text.includes('\n')) textLabels.set(id, text);
    }
}

const mods = 0x0caef606;
const element = 0x77f2b89e;
const nameId = 0xe6e17f14;

async function vehicleIndex() {
    for (const which of ['packs', 'data']) {
        const archiveIndex = which === 'packs' ? archive : await index('data.json');
        const file = which === 'packs' ? packsPath : resolve(packsPath, '..', 'data.rpf');
        if ((await stat(file)).size !== archiveIndex.size) throw new Error('Vehicle archive size differs from the OpenVI index');
        const fd = await open(file, 'r');
        try {
            for (const entry of archiveIndex.entries) {
                const system = entry.streams?.[0];
                if (entry.sub !== '7a' || !system || system[2] > 16 * 1024 * 1024) continue;
                const [at, packed, size] = system;
                const compressed = Buffer.alloc(packed);
                if ((await fd.read(compressed, 0, packed, at)).bytesRead !== packed) continue;
                let data;
                try { data = inflateSync(compressed, { maxOutputLength: size }); } catch { continue; }
                if (which === 'data' && data.includes(Buffer.from([0x89, 0x88, 0x47, 0xa8]))) {
                    try {
                        const { blocks } = parseMeta(data);
                        if (blocks.some(block => block.type === textRefs)) textTables.push([data, blocks]);
                    } catch { /* A different resource uses the same bytes. */ }
                }
                if (!data.includes(Buffer.from([0x06, 0xf6, 0xae, 0x0c]))) continue;
                let meta;
                try { meta = parseMeta(data); } catch { continue; }
                const elements = new Map(meta.records(element).map(row => [
                    meta.read32(element, row, nameId),
                    drawables.get(meta.read64(element, row, 0x8605bf0e)) ??
                        baseNames.get(meta.read32(element, row, 0x8605bf0e)),
                ]));
                for (const row of meta.records(mods)) {
                    const id = meta.read32(mods, row, nameId);
                    const slot = meta.read32(mods, row, 0x37a6f9ef);
                    if (!id || !slot) continue;
                    const meshes = meta.list32(mods, row, 0x7e5d1612).map(id => elements.get(id)).filter(Boolean);
                    const label = baseNames.get(id) ?? (new Set(meshes).size === 1 ? meshes[0] : undefined);
                    const existing = vehicleMods.get(id);
                    const localized = labels.map(field => meta.read32(mods, row, field)).find(Boolean);
                    if (!existing) vehicleMods.set(id, { slot, label, localized });
                    else if (existing.slot !== slot) existing.slot = 0;
                    else if (!existing.label && label) existing.label = label;
                }
            }
        } finally {
            await fd.close();
        }
    }
}

await vehicleIndex();
if (vehicleMods.size === 0) throw new Error('No vehicle modification records found');
const wantedVehicleLabels = new Set(vehicleMods.keys());
for (const { localized } of vehicleMods.values()) if (localized) wantedVehicleLabels.add(localized);
for (const [data, blocks] of textTables) collectText(data, blocks, wantedVehicleLabels);
const vehicleStrings = [Buffer.from([0])];
let vehicleStringBytes = 1;
const vehicleRows = [];
for (const [id, { slot, label, localized }] of [...vehicleMods.entries()].sort((a, b) => a[0] - b[0])) {
    const row = Buffer.alloc(12);
    row.writeUInt32LE(id, 0);
    row.writeUInt32LE(slot, 4);
    const text = textLabels.get(localized) ?? textLabels.get(id) ?? label?.replace(/_hi$/, '').split('_').filter(Boolean).join(' ');
    if (text) {
        const bytes = Buffer.from(text + '\0');
        row.writeUInt32LE(vehicleStringBytes, 8);
        vehicleStrings.push(bytes);
        vehicleStringBytes += bytes.length;
    }
    vehicleRows.push(row);
}
await writeFile(new URL('../src/openvi-vehicle-mods.bin', import.meta.url), Buffer.concat([
    Buffer.from(Uint32Array.of(vehicleRows.length).buffer), ...vehicleRows, ...vehicleStrings,
]));
console.log('Indexed %d vehicle options, %d with archive names', vehicleRows.length, vehicleStrings.length - 1);
