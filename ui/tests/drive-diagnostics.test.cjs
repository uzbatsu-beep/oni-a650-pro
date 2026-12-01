const test = require('node:test');
const assert = require('node:assert/strict');
const { outputDirection, describeFault } = require('../drive-diagnostics.js');

test('direction comes from bit 1 of a confirmed word, including a valid zero', () => {
  assert.equal(outputDirection(null), null);
  assert.equal(outputDirection(undefined), null);
  assert.equal(outputDirection(0), 0);
  assert.equal(outputDirection(1), 0);
  assert.equal(outputDirection(0x1042), 1);
});

test('alarm state takes precedence over missing or not-yet-updated fault code', () => {
  for (const code of [0, null]) {
    assert.equal(describeFault(6, code, []).active, true);
    assert.match(describeFault(6, code, []).detail, /2100H = 6/);
  }
  assert.equal(describeFault(4, null, []).label, 'Нет данных');
  assert.equal(describeFault(null, null, []).label, 'Нет данных');
  assert.equal(describeFault(4, 0, []).label, '00 · Норма');
});

test('a reported fault remains identifiable when state or its catalog entry is missing', () => {
  const catalog = [{ code: 'Err14', description: 'Перегрев', action: 'Проверить охлаждение' }];
  const known = describeFault(null, 14, catalog);
  assert.equal(known.active, true);
  assert.equal(known.detail, catalog[0].description);
  assert.equal(known.action, catalog[0].action);
  assert.match(describeFault(4, 99, catalog).label, /Err99/);
});

// Err18 references must agree with the A650M parameter catalog in both consumers.
test('Err18 timeout is F15.03; F15.04 is response delay', () => {
  const fs = require('node:fs');
  const path = require('node:path');
  const html = fs.readFileSync(path.join(__dirname, '../index.html'), 'utf8');
  const csv = fs.readFileSync(path.join(__dirname, '../../src-tauri/data/errors.csv'), 'utf8');
  const parameters = fs.readFileSync(path.join(__dirname, '../../src-tauri/data/parameters.csv'), 'utf8');
  const catalog = JSON.parse(html.match(/const FAULT_CATALOG = (.*);/)[1]);
  const err = catalog.find(e => e.code === 'Err18');
  const row = csv.split(/\r?\n/).find(line => line.startsWith('Err18,'));
  const help = html.match(/6\. Диагностика связи RS-485 и ошибки Err18[\s\S]*?<\/ul>/)[0];
  for (const value of [err.action, err.notes, row]) {
    assert.match(value, /F15\.03/);
    assert.doesNotMatch(value, /F15\.04/);
  }
  assert.match(help, /F15\.03<\/b> \(Коммуникационный тайм-аут/);
  assert.match(help, /F15\.04<\/b> задаёт задержку ответа/);
  assert.match(parameters, /^F15\.03,F15,"Коммуникационный тайм-аут/m);
  assert.match(parameters, /^F15\.04,F15,"Время задержки ответа/m);
});

test('command source is decoded independently of direction and never guessed',()=>{
  const {commandSource}=require('../drive-diagnostics.js');
  assert.equal(commandSource(null),null);assert.equal(commandSource(-1),null);
  assert.equal(commandSource(0),'Пульт');assert.equal(commandSource(4),'Клеммы');
  assert.equal(commandSource(8),'Связь');assert.equal(commandSource(10),'Связь');assert.equal(commandSource(12),'Резерв');
});
