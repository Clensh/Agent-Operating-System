// Optional headless checks for the real console assets. All responses come
// from this checkout. No credentials, workspace service or external network.
'use strict';
const { test, before, after } = require('node:test');
const assert = require('node:assert/strict');
const { chromium } = require('playwright-core');
const path = require('node:path');

const root = path.resolve(__dirname, '../../web');
const host = 'https://console.invalid';
let browser;

before(async () => { browser = await chromium.launch(); });
after(async () => { await browser?.close(); });

async function pageFor(t, width = 900, colorScheme = 'light') {
  const page = await browser.newPage({ viewport: { width, height: 660 }, colorScheme });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  page.setDefaultTimeout(4500);
  await page.route('**/*', async route => {
    const url = new URL(route.request().url());
    const file = url.pathname === '/' ? 'index.html' : url.pathname.slice(1);
    if (url.origin !== host || !/^(?:fonts\/)?[A-Za-z0-9._-]+\.(?:html|css|js|woff2|svg)$/.test(file)) {
      return route.fulfill({ status: 404 });
    }
    const asset = path.join(root, file);
    return route.fulfill({ path: asset });
  });
  await page.goto(host);
  await page.locator('#login').waitFor();
  await page.evaluate(() => document.fonts.ready);
  return page;
}

for (const [width, scheme] of [[320, 'dark'], [960, 'light']]) {
  test(`sign in and recover from an expired code at ${width}px`, async t => {
    const page = await pageFor(t, width, scheme);
    const input = page.getByLabel('One-time code');
    const send = page.getByRole('button', { name: 'Connect', exact: true });
    assert.equal(await input.getAttribute('type'), 'password');
    await send.click();
    assert.equal(await input.getAttribute('aria-invalid'), 'true');
    await input.fill('expired-fixture');
    await send.click();
    await page.getByText('This code has expired', { exact: false }).waitFor();
    assert.equal(await input.inputValue(), '');
    assert(await send.isEnabled());
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  });
}

async function setup(page) {
  await page.evaluate(async () => {
    const { preview, showSteps } = await import('/pipeline.js');
    const test = document.createElement('main');
    test.id = 'job-output';
    test.innerHTML = '<form><details id="ci-plan"><summary>Preview pipeline</summary>'+
      '<div class="ci-body"></div></details></form><section class="pipeline"></section>';
    document.body.replaceChildren(test);
    preview(test, async () => ({
      steps: [{ id:'check', worker_pool: {
        phase_workers: { BUILD_WORKERS:1, TEST_WORKERS:4 },
        env:[{name:'TEST_WORKERS',max:4},{name:'BUILD_WORKERS',max:2}],
        memory_limited_phases:['BUILD_WORKERS'], task_limited_phases:['BUILD_WORKERS']
      }}],
      waves:[['check']], thread_plan:{check:4}
    }));
    window.draw = (rows, elapsed = () => '3s') => showSteps(test.querySelector('section'), rows, elapsed);
  });
}

test('pipeline preview keeps phase sizes separate on a narrow screen', async t => {
  const page = await pageFor(t, 320, 'dark');
  await setup(page);
  await page.getByText('Preview pipeline').click();
  const body = page.locator('.ci-waves');
  await body.waitFor();
  const text = await body.innerText();
  assert.match(text, /Test 4/);
  assert.match(text, /Build 1/);
  assert.match(text, /memory and task/i);
  assert(text.indexOf('Test 4') < text.indexOf('Build 1'));
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test('completed groups expose their scheduling floor on a narrow screen', async t => {
  const page = await pageFor(t, 320, 'dark');
  await setup(page);
  await page.evaluate(() => {
    window.draw([3702000, undefined, 9000000].map((lower_bound_us,i) => ({
      id:'test-'+i, state:'passed', elapsed_ms:4200,
      suite:{ groups:8, finished:8, passed:8, execution_ms:4100, lower_bound_us }
    })));
  });
  const rows = page.locator('.ci-steps li');
  assert.match(await rows.first().innerText(), /execution · 3s scheduling floor/);
  assert.equal(await rows.filter({ hasText:'scheduling floor' }).count(), 1);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test('short groups fit inside their execution interval', async t => {
  const page = await pageFor(t, 320, 'light');
  await setup(page);
  await page.evaluate(() => {
    window.draw([0,999,1000,2874].map((elapsed_us,i) => ({
      id:'test-'+i, state:'passed', elapsed_ms:3,
      suite:{ groups:2, finished:2, passed:2, execution_ms:2, lower_bound_us:elapsed_us,
        slowest:{ id:'unit', elapsed_us } }
    })), job => job.elapsed_ms+' ms');
  });
  const rows = page.locator('.ci-steps li');
  for (const [i, expected] of ['0 µs','999 µs','1 ms','2 ms'].entries()) {
    assert((await rows.nth(i).innerText()).includes('Slowest unit '+expected));
  }
  assert.equal(await rows.filter({ hasText:'scheduling floor' }).count(), 2);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test('job rows preserve failed steps, worker range and focus during live updates', async t => {
  const page = await pageFor(t, 356);
  await setup(page);
  await page.evaluate(() => {
    const rows = Array.from({length:10}, (_, i) => ({id:'test-'+i, state:'passed', workers:1}));
    rows[0] = { id:'first', state:'failed', reported_tests:14, min_workers:1, workers:4 };
    rows[1] = { id:'<img onerror=alert(1)>', state:'running', started:1, workers:1 };
    window.rows = rows;
    window.draw(rows);
  });
  assert.equal(await page.locator('.ci-steps li:visible').count(), 6);
  assert.equal(await page.locator('.ci-steps img').count(), 0);
  const failure = page.locator('li:visible').filter({ hasText:'first' });
  assert.match(await failure.innerText(), /1–4 workers/);
  const toggle = page.locator('[aria-controls="step-rows"]');
  await toggle.click();
  await page.evaluate(() => window.draw(window.rows));
  assert.equal(await page.locator('.ci-steps li:visible').count(), 10);
  assert.equal(await toggle.evaluate(el => el === document.activeElement), true);
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
});

test('overview overlaps two Git reads and keeps out-of-order results with their projects', async t => {
  const page = await pageFor(t);
  await page.route('**/api/projects', route => route.fulfill({ json: ['a','b','c','d','e'] }));
  await page.evaluate(async () => {
    const { overviewList } = await import('/projects.js');
    document.body.innerHTML = '<section id="project-list"></section>';
    const original = window.fetch;
    const pending = new Map();
    window.reads = [];
    window.finish = name => {
      pending.get(name)();
      pending.delete(name);
    };
    window.fetch = async (url, options) => {
      if (url !== '/api/tool') return original(url, options);
      const { project, tool } = JSON.parse(options.body);
      if (tool !== 'git_state') throw new Error(tool);
      window.reads.push(project);
      await new Promise(resolve => pending.set(project, resolve));
      if (project === 'b') return Response.json({}, { status: 503 });
      return Response.json({ branch:'dev-'+project, staged:0, modified:0,
        untracked:Number(project === 'c'), conflicts:0 });
    };
    window.rendered = overviewList();
  });
  const calls = async count => {
    await page.waitForFunction(n => window.reads.length >= n, count);
    return page.evaluate(() => window.reads);
  };
  assert.deepEqual(await calls(2), ['a','b']);
  await page.evaluate(() => window.finish('b'));
  assert.deepEqual(await calls(3), ['a','b','c']);
  await page.evaluate(() => window.finish('c'));
  assert.deepEqual(await calls(4), ['a','b','c','d']);
  await page.evaluate(async () => {
    window.finish('d');
    window.finish('a');
    await window.rendered;
  });
  const labels = await page.locator('#project-list small').allInnerTexts();
  assert.deepEqual(labels, ['dev-a · Clean','Git status unavailable','dev-c · Local changes','dev-d · Clean']);
});
