import {createHash} from "node:crypto";
import {readFileSync, mkdirSync, existsSync, writeFileSync} from "node:fs";
import {join} from "node:path";

const [mode, directory] = process.argv.slice(2);
if (!directory || !["capture", "check"].includes(mode)) throw Error("Expected capture|check DIRECTORY");
const inputs = JSON.parse(readFileSync(new URL("inputs.json", import.meta.url)));
if (mode === "capture") mkdirSync(directory, {recursive:true});
let checked = 0, fetches = 0;
for (const {url, size, sha256} of Object.values(inputs).flat()) {
    const u = new URL(url);
    if (u.origin !== "https://files.pythonhosted.org" || !/^[0-9a-f]{64}$/.test(sha256)) {
        throw Error("unrecognized input");
    }
    const path = join(directory, sha256);
    const capture = mode === "capture" && !existsSync(path);
    let raw;
    if (capture) {
        const response = await fetch(url, {redirect:"error"});
        if (!response.ok) throw Error(url+" HTTP "+response.status);
        raw = Buffer.from(await response.arrayBuffer());
        fetches++;
    } else raw = readFileSync(path);
    if (raw.length !== size || createHash("sha256").update(raw).digest("hex") !== sha256) {
        throw Error("invalid input "+url);
    }
    if (capture) writeFileSync(path,raw,{flag:"wx"});
    checked++;
}
console.log({checked,fetches});
