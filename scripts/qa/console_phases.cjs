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
    window.draw = rows => showSteps(test.querySelector('section'), rows, () => '3s');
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
