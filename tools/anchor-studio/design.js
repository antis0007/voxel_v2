// Vocabularies come from the compiler's catalog (GET /api/catalog); call setCatalog before anything else.
export let roles = [];
export let roomTypes = {};
export let colors = {};
export let materials = [];
export let roofs = [];
export let windowStyles = [];

export function setCatalog(catalog) {
    const names = value => Array.isArray(value) && value.every(n => typeof n === "string");
    if (!catalog || !names(catalog.roles) || !names(catalog.roofs) || !names(catalog.windows) || !names(catalog.materials)
        || !Array.isArray(catalog.rooms) || typeof catalog.colours !== "object" || !catalog.roles.length || !catalog.rooms.length) {
        throw Error("The building catalog is unreadable.");
    }
    roles = [...catalog.roles];
    roomTypes = Object.fromEntries(catalog.rooms.map(r => [String(r.name), String(r.colour)]));
    colors = { ...catalog.colours };
    materials = [...catalog.materials];
    roofs = [...catalog.roofs];
    windowStyles = [...catalog.windows];
}

// Template defaults per building type: roof, windows, floors, palette (walls, frames, base, floor, roof, glass).
const styles = {
    Apartments: ["Hip", "Panes", 3, ["WeatheredBricks", "DressedStone", "WeatheredBricks", "Planks", "RoofTiles", "WindowGlass"]],
    Clinic: ["Flat", "Panes", 2, ["LimePlaster", "Concrete", "WeatheredBricks", "GlazedTiles", "SteelPlate", "WindowGlass"]],
    Offices: ["Flat", "Glazed", 6, ["Concrete", "SteelPlate", "WeatheredBricks", "DressedStone", "SteelPlate", "WindowGlass"]],
    Workshop: ["Gable", "Panes", 1, ["WeatheredBricks", "RustedSteel", "WeatheredBricks", "Concrete", "SteelPlate", "WindowGlass"]],
    Relay: ["Lean", "Slits", 2, ["Basalt", "SteelPlate", "CarvedStone", "DressedStone", "BronzeBlock", "WindowGlass"]],
};
function style(role) {
    const [roof, windows, floors, palette] = styles[role] ?? ["Flat", "Panes", 1, []];
    const pick = (value, list) => list.includes(value) ? value : list[0];
    const fallback = materials.find(n => /brick|stone|concrete/i.test(n)) ?? materials[0];
    return [pick(roof, roofs), pick(windows, windowStyles), floors,
        Array.from({ length: 6 }, (_, i) => materials.includes(palette[i]) ? palette[i] : fallback)];
}

/** Palette from another building type's template, for "Make a variation". */
export function stylePalette(seed) {
    return style(roles[seed % roles.length])[3];
}

const room = (role, x, z, right, back) => ({ role, box: [x, z, right, back] });

// ---- Per-floor plans -------------------------------------------------------
// d.rooms / d.doors hold the ground plan. d.sections = [{floor, rooms, doors}] sorted by floor; a section
// replaces the plan for its storey and every storey above until the next section.

function sectionFor(d, floor) {
    let found = null;
    for (const s of d.sections) if (s.floor <= floor && s.floor < d.floors) found = s;
    return found;
}

/** The {rooms, doors} plan used on a storey (live references into the design). */
export function effectivePlan(d, floor) {
    return floor > 0 ? sectionFor(d, floor) ?? d : d;
}
export function hasSection(d, floor) {
    return d.sections.some(s => s.floor === floor);
}
/** Gives an upper storey its own plan by copying the inherited one. Returns true if a section was created. */
export function ensureSection(d, floor) {
    if (floor < 1 || hasSection(d, floor)) return false;
    const { rooms, doors } = structuredClone(effectivePlan(d, floor));
    d.sections.push({ floor, rooms, doors });
    d.sections.sort((a, b) => a.floor - b.floor);
    return true;
}
export function removeSection(d, floor) {
    d.sections = d.sections.filter(s => s.floor !== floor);
}
function allPlans(d) { return [d, ...d.sections]; }

const findRoom = (rooms, x, z) => rooms.findIndex(({ box: [a, b, c, e] }) => x >= a && z >= b && x < c && z < e);

export function roomAt(d, floor, x, z) {
    return findRoom(effectivePlan(d, floor).rooms, x, z);
}

function cutRoom(r, [a, b, c, e]) {
    const [x, z, w, h] = r.box;
    const left = Math.max(x, a), front = Math.max(z, b), right = Math.min(w, c), back = Math.min(h, e);
    if (left >= right || front >= back) return [r];
    return [
        [x, z, left, h], [right, z, w, h], [left, z, right, front], [left, back, right, h],
    ].filter(([x0, z0, x1, z1]) => x0 < x1 && z0 < z1).map(box => ({ role: r.role, box }));
}

export function putRoom(d, floor, box, role) {
    const plan = effectivePlan(d, floor);
    plan.rooms = plan.rooms.flatMap(r => cutRoom(r, box));
    plan.rooms.push({ role, box });
    trimOpenings(d);
    return plan.rooms.length - 1;
}

export function fillGaps(d, floor, role) {
    const plan = effectivePlan(d, floor);
    const empty = (x, z) => findRoom(plan.rooms, x, z) === -1;
    for (let z = 0; z < d.nz; z++) for (let x = 0; x < d.nx; x++) {
        if (!empty(x, z)) continue;
        let right = x + 1, back = z + 1;
        while (right < d.nx && empty(right, z)) right++;
        while (back < d.nz && Array.from({ length: right - x }, (_, i) => empty(x + i, back)).every(Boolean)) back++;
        plan.rooms.push(room(role, x, z, right, back));
    }
}

function neighbours(rooms, [axis, x, z]) {
    return axis === "X" ? [findRoom(rooms, x - 1, z), findRoom(rooms, x, z)] : [findRoom(rooms, x, z - 1), findRoom(rooms, x, z)];
}
const doorFits = (rooms, door) => {
    const [a, b] = neighbours(rooms, door);
    return a !== -1 && b !== -1 && a !== b;
};
export function validDoor(d, floor, door) {
    return doorFits(effectivePlan(d, floor).rooms, door);
}

export function trimOpenings(d) {
    for (const plan of allPlans(d)) plan.doors = plan.doors.filter(door => doorFits(plan.rooms, door));
    d.entrances = d.entrances.filter(([side, n]) => n >= 0 && n < (["Left", "Right"].includes(side) ? d.nz : d.nx));
    if (d.stairs && !validStair(d, ...d.stairs)) d.stairs = null;
}

export function resize(d, nx, nz) {
    d.nx = nx; d.nz = nz;
    for (const plan of allPlans(d)) {
        plan.rooms = plan.rooms.map(({ role, box: [x, z, w, h] }) => room(role, x, z, Math.min(nx, w), Math.min(nz, h)))
            .filter(({ box: [a, b, c, e] }) => a < c && b < e);
    }
    trimOpenings(d);
}

export function autoDoors(d, floor) {
    const plan = effectivePlan(d, floor);
    const pairs = new Map();
    for (let z = 0; z < d.nz; z++) for (let x = 0; x < d.nx; x++) {
        for (const axis of ["X", "Z"]) {
            const edge = [axis, x, z];
            if (!doorFits(plan.rooms, edge)) continue;
            const [a, b] = neighbours(plan.rooms, edge).sort((a, b) => a - b);
            const key = a + "/" + b;
            if (!pairs.has(key)) pairs.set(key, { a, b, edges: [] });
            pairs.get(key).edges.push(edge);
        }
    }
    const sets = plan.rooms.map((_, i) => i);
    const root = i => { while (sets[i] !== i) i = sets[i]; return i; };
    plan.doors = [];
    for (const { a, b, edges } of pairs.values()) {
        if (root(a) === root(b)) continue;
        sets[root(a)] = root(b);
        plan.doors.push(edges[Math.floor(edges.length / 2)]);
    }
}

/** The 2 × 2 stair at (x, z) must sit inside one room on every storey. */
export function validStair(d, x, z) {
    for (let floor = 0; floor < d.floors; floor++) {
        const rooms = effectivePlan(d, floor).rooms;
        const n = findRoom(rooms, x, z);
        if (n < 0 || ![[x + 1, z], [x, z + 1], [x + 1, z + 1]].every(([a, b]) => findRoom(rooms, a, b) === n)) return false;
    }
    return true;
}
export function autoStairs(d) {
    const fits = [];
    for (let x = 0; x < d.nx - 1; x++) for (let z = 0; z < d.nz - 1; z++) {
        if (validStair(d, x, z)) fits.push([x, z]);
    }
    const distance = ([x, z]) => Math.abs(x + 1 - d.nx / 2) + Math.abs(z + 1 - d.nz / 2);
    d.stairs = fits.sort((a, b) => distance(a) - distance(b))[0] ?? null;
}

/** Mirrors one storey's plan, or the whole building (all plans, entrances, stairs) when floor is omitted. */
export function mirror(d, floor = null) {
    const flip = plan => {
        plan.rooms = plan.rooms.map(({ role, box: [x, z, w, h] }) => room(role, d.nx - w, z, d.nx - x, h));
        plan.doors = plan.doors.map(([axis, x, z]) => [axis, d.nx - x - (axis === "Z" ? 1 : 0), z]);
    };
    if (floor !== null) {
        flip(effectivePlan(d, floor));
        trimOpenings(d);
        return;
    }
    allPlans(d).forEach(flip);
    d.entrances = d.entrances.map(([side, n]) => side === "Left" ? ["Right", n] : side === "Right" ? ["Left", n] : [side, d.nx - 1 - n]);
    if (d.stairs) d.stairs[0] = d.nx - 2 - d.stairs[0];
}

// ---- Templates -------------------------------------------------------------

/** Rooms for one side strip [x0, x1) running front to back, merging consecutive rows of the same use. */
function strip(rooms, x0, x1, uses) {
    if (x0 >= x1) return;
    let z = 0;
    while (z < uses.length) {
        let end = z + 1;
        while (end < uses.length && uses[end] === uses[z]) end++;
        rooms.push(room(uses[z], x0, z, x1, end));
        z = end;
    }
}
/** nz row uses: `front` for the first rows, `back` for the last row, `body` between. */
function rows(nz, front, frontRows, body, back) {
    return Array.from({ length: nz }, (_, z) => z < frontRows ? front : back && z === nz - 1 ? back : body);
}

export function template(role, nx = 6, nz = 4) {
    const [roof, windows, floors, palette] = style(role);
    const d = { role, nx, nz, bay: 4, height: 4, floors, roof, windows, palette,
        stairs: null, age: 0.08, seed: 424242, rooms: [], doors: [], entrances: [], sections: [] };
    const left = Math.max(1, Math.floor(nx / 2) - 1), core = left + 2;
    if (nx < 4 || nz < 3) {
        const use = { Apartments: "Living", Clinic: "Lobby", Offices: "Lobby" }[role] ?? "Workshop";
        d.rooms.push(room(use, 0, 0, nx, nz));
    } else if (role === "Workshop" || role === "Relay") {
        const mid = Math.floor(nx / 2);
        d.rooms.push(room("Workshop", 0, 0, nx, nz - 1), room("Store", 0, nz - 1, mid, nz), room("Store", mid, nz - 1, nx, nz));
    } else {
        // A passage core front to back, rooms either side; floor 1 and up get their own plan.
        const ground = { Apartments: ["Shop", "Shop", "Store", "Lobby", "Bathroom"],
            Clinic: ["Lobby", "Ward", null, "Ward", "Bathroom"], Offices: ["Lobby", "Office", null, "Office", "Bathroom"] }[role];
        const upper = { Apartments: ["Living", "Kitchen", null, "Bedroom", "Bathroom"],
            Clinic: ["Ward", "Ward", null, "Ward", "Bathroom"], Offices: ["Office", "Office", null, "Office", "Bathroom"] }[role];
        const half = Math.ceil(nz / 2);
        const fill = (plan, [front, body, back, side, end]) => {
            plan.rooms.push(room("Passage", left, 0, core, nz));
            strip(plan.rooms, 0, left, rows(nz, front, half, body, back));
            strip(plan.rooms, core, nx, rows(nz, side, 0, side, end));
        };
        fill(d, ground);
        if (floors > 1) {
            const section = { floor: 1, rooms: [], doors: [] };
            fill(section, upper);
            d.sections.push(section);
        }
    }
    d.entrances = [["Front", Math.floor(nx / 2)], ["Back", Math.floor(nx / 2)]];
    for (let floor = 0; floor < Math.max(1, ...d.sections.map(s => s.floor + 1)); floor++) {
        if (floor === 0 || hasSection(d, floor)) autoDoors(d, floor);
    }
    autoStairs(d);
    if (!d.stairs) { d.floors = 1; d.sections = []; }
    return d;
}

// ---- VXPLAN text -----------------------------------------------------------

export function serialize(d) {
    const plan = p => [...p.rooms.map(r => "room " + r.role + " " + r.box.join(" ")), ...p.doors.map(e => "door " + e.join(" "))];
    return [
        "VXPLAN 2", "role " + d.role, "size " + d.nx + " " + d.nz, "bay " + d.bay, "height " + d.height,
        "floors " + d.floors, "roof " + d.roof, "windows " + d.windows, "age " + d.age, "seed " + d.seed,
        "palette " + d.palette.join(" "), ...(d.stairs ? ["stairs " + d.stairs.join(" ")] : []),
        ...plan(d), ...d.entrances.map(e => "entrance " + e.join(" ")),
        ...d.sections.filter(s => s.floor >= 1 && s.floor < d.floors).flatMap(s => ["floor " + s.floor, ...plan(s)]),
        "",
    ].join("\n");
}

export function parse(source) {
    const [magic, ...lines] = source.split(/\r?\n/).map(l => l.trim()).filter(l => l && !l.startsWith("#"));
    if (magic !== "VXPLAN 1" && magic !== "VXPLAN 2") throw Error("Open a VXPLAN design exported by Anchor Studio.");
    const d = { ...template(roles.includes("Workshop") ? "Workshop" : roles[0]), rooms: [], doors: [], entrances: [], stairs: null, sections: [] };
    let plan = d;
    for (const line of lines) {
        const [key, ...args] = line.split(/\s+/);
        const [a, b] = args;
        if (plan !== d && key !== "room" && key !== "door" && key !== "floor") {
            throw Error("Only rooms and doors can follow a floor line.");
        }
        switch (key) {
            case "size": [d.nx, d.nz] = args.map(Number); break;
            case "stairs": d.stairs = args.map(Number); break;
            case "palette": d.palette = args; break;
            case "room": plan.rooms.push({ role: a, box: args.slice(1).map(Number) }); break;
            case "door": plan.doors.push([a, ...args.slice(1).map(Number)]); break;
            case "entrance": d.entrances.push([a, Number(b)]); break;
            case "floor": {
                const floor = Number(a);
                const last = d.sections.at(-1)?.floor ?? 0;
                if (magic !== "VXPLAN 2" || !Number.isInteger(floor) || floor <= last) throw Error("Floor sections must count upwards from 1.");
                plan = { floor, rooms: [], doors: [] };
                d.sections.push(plan);
                break;
            }
            case "role": case "roof": case "windows": d[key] = a; break;
            case "bay": case "height": case "floors": case "seed": case "age": d[key] = Number(a); break;
            default: throw Error("Unknown design setting: " + key);
        }
    }
    const plans = allPlans(d);
    if (![d.nx, d.nz, d.floors].every(n => Number.isInteger(n) && n >= 1 && n <= 24)
        || !roles.includes(d.role) || d.palette.length !== 6
        || !roofs.includes(d.roof) || !windowStyles.includes(d.windows)
        || ![d.bay, d.height, d.age, d.seed].every(Number.isFinite)
        || d.sections.some(s => s.floor >= d.floors)
        || !plans.every(p => p.rooms.every(r => roomTypes[r.role] && r.box.length === 4 && r.box.every(Number.isInteger)))
        || !plans.every(p => p.doors.every(([axis, x, z]) => ["X", "Z"].includes(axis) && Number.isInteger(x) && Number.isInteger(z)))
        || !d.entrances.every(([side, bay]) => ["Front", "Back", "Left", "Right"].includes(side) && Number.isInteger(bay))
        || d.stairs && (d.stairs.length !== 2 || !d.stairs.every(Number.isInteger))) throw Error("Some design settings are unreadable.");
    return d;
}

export function decodeBlueprint(buffer) {
    const bytes = new Uint8Array(buffer), data = new DataView(buffer), decoder = new TextDecoder();
    if (decoder.decode(bytes.slice(0, 8)) !== "VXBLUEPR" || data.getUint16(8, true) !== 1) throw Error("Blueprint response is unreadable.");
    const size = [10, 12, 14].map(offset => data.getUint16(offset, true));
    const count = data.getUint16(16, true);
    let at = 18;
    const palette = Array.from({ length: count }, () => {
        const length = bytes[at++];
        const name = decoder.decode(bytes.slice(at, at + length));
        at += length;
        return name;
    });
    const runs = data.getUint32(at, true); at += 4;
    const cells = new Uint8Array(size.reduce((a, b) => a * b, 1));
    let cell = 0;
    for (let i = 0; i < runs; i++) {
        const id = bytes[at++];
        let n = 0, shift = 0, byte;
        do { byte = bytes[at++]; n |= (byte & 127) << shift; shift += 7; } while (byte & 128);
        if (cell + n > cells.length || n < 1 || id >= palette.length) throw Error("Blueprint response is incomplete.");
        cells.fill(id, cell, cell + n); cell += n;
    }
    if (cell !== cells.length || at !== bytes.length - 8) throw Error("Blueprint response is incomplete.");
    return { size, palette, cells };
}
