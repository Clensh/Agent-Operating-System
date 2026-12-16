// Called only by an explicit terminal command in a trusted project.
// Resolve the same Node packages a project can import. No npx, installs,
// request to the application's servers or access to a user's profile.
import { createRequire } from 'node:module';
import { join } from 'node:path';

const load = createRequire(join(process.cwd(), 'package.json'));

function findDriver() {
    for (const name of ['playwright', '@playwright/test', 'playwright-core']) {
        let path;
        try {
            path = load.resolve(name);
        } catch (error) {
            if (error.code === 'MODULE_NOT_FOUND') continue;
            throw error;
        }
        // Do not mistake broken dependencies for a missing package.
        const api = load(path);
        const { version } = load(name + '/package.json');
        return { api, version, name };
    }
}

function failure(error, stage) {
    const message = String(error?.message);
    if (/executable doesn't exist|executable.*not found/i.test(message)) return 'missing_browser';
    if (/missing dependencies|missing libraries|error while loading shared libraries/i.test(message)) return 'host_libraries';
    if (error?.name === 'TimeoutError') return 'timeout';
    return stage;
}

async function probe(api, engine) {
    const start = performance.now();
    const row = { engine, ok: false };
    let browser, stage = 'launch_failed';
    try {
        // Chromium's default headless shell can be installed on its own.
        // Also check the project's full executable when explicitly requested.
        const full = engine === 'chromium-full';
        const launcher = full ? api.chromium : api[engine];
        const options = { headless: true, timeout: 15_000 };
        if (full) options.executablePath = launcher.executablePath();
        browser = await launcher.launch(options);
        row.version = browser.version();
        stage = 'page_failed';
        const page = await browser.newPage({ offline: true });
        await page.setContent('<!doctype html><title>Agent OS</title><p>Ready</p>', { timeout: 5_000 });
        row.ok = await page.evaluate(() => document.title === 'Agent OS'
            && document.querySelector('p')?.getBoundingClientRect().height > 0);
        if (!row.ok) row.error = 'render_failed';
    } catch (error) {
        row.error = failure(error, stage);
    } finally {
        if (browser) {
            try {
                await browser.close();
            } catch {
                row.ok = false;
                row.error ??= 'close_failed';
            }
        }
        row.elapsed_ms = Math.round(performance.now() - start);
    }
    return row;
}

const result = { ok: false, node: process.version, browsers: [] };
let driver;
try {
    driver = findDriver();
} catch {
    result.error = 'driver_load_failed';
}
if (driver) {
    result.driver = driver.name;
    result.version = driver.version;
    for (const name of process.argv.slice(1)) result.browsers.push(await probe(driver.api, name));
    result.ok = result.browsers.length > 0 && result.browsers.every(row => row.ok);
} else {
    result.error ??= 'missing_driver';
}
console.log(JSON.stringify(result));
process.exitCode = result.ok ? 0 : 1;
