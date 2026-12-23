import test from 'node:test';
import assert from 'node:assert/strict';

import {actionPoint, FADE_MS, isActionExec, isPlannerRequest, labelFor, parseLine, pointToStage, VISIBLE_MS} from './lib.js';

test('parseLine parses server JSON lines', () => {
    const msg = parseLine('{"type":"trace","event":{"event":"action_exec","tick":3}}');
    assert.equal(msg.type, 'trace');
    assert.equal(msg.event.event, 'action_exec');
    // Whitespace around the line is fine.
    assert.ok(parseLine('  {"type":"status"}  '));
});

test('parseLine rejects junk', () => {
    assert.equal(parseLine(''), null);
    assert.equal(parseLine('   '), null);
    assert.equal(parseLine('not json'), null);
    assert.equal(parseLine('{"unclosed":'), null);
    assert.equal(parseLine('null'), null);
    assert.equal(parseLine('42'), null);
    assert.equal(parseLine('"text"'), null);
    assert.equal(parseLine(null), null);
    assert.equal(parseLine(undefined), null);
});

test('trace events are recognised by name', () => {
    const exec = {
        type: 'trace',
        event: {event: 'action_exec', tick: 1, action: {action: 'click', at: {x: 0.5, y: 0.25}}},
    };
    assert.ok(isActionExec(exec));
    assert.ok(!isPlannerRequest(exec));

    const plan = {type: 'trace', event: {event: 'planner_request', tick: 2, effort: 'high'}};
    assert.ok(isPlannerRequest(plan));
    assert.ok(!isActionExec(plan));

    assert.ok(!isActionExec({type: 'status', status: {state: 'running'}}));
    assert.ok(!isActionExec(null));
    assert.ok(!isActionExec({type: 'trace'}));
});

test('actionPoint returns the 0-1 point or null', () => {
    const click = {event: {action: {action: 'click', at: {x: 0.42, y: 0.18}}}};
    assert.deepEqual(actionPoint(click), {x: 0.42, y: 0.18});

    const scroll = {event: {action: {action: 'scroll', at: {x: 0.1, y: 0.2}, dx: 0, dy: 3}}};
    assert.deepEqual(actionPoint(scroll), {x: 0.1, y: 0.2});

    const wait = {event: {action: {action: 'wait', ms: 100}}};
    assert.equal(actionPoint(wait), null);
    const press = {event: {action: {action: 'press', combo: ['CTRL', 'C']}}};
    assert.equal(actionPoint(press), null);
    assert.equal(actionPoint({}), null);
    assert.equal(actionPoint(null), null);
});

test('pointToStage mirrors NormPoint::to_pixels', () => {
    // Same values the Rust unit tests use for a 1280x800 screen.
    assert.deepEqual(pointToStage({x: 0, y: 0}, 1280, 800), {x: 0, y: 0});
    assert.deepEqual(pointToStage({x: 1, y: 1}, 1280, 800), {x: 1279, y: 799});
    assert.deepEqual(pointToStage({x: 0.5, y: 0.5}, 1280, 800), {x: 640, y: 400});
    // NaN becomes 0, out-of-range clamps, like clamp_unit().
    assert.deepEqual(pointToStage({x: Number.NaN, y: 7}, 1280, 800), {x: 0, y: 799});
    assert.deepEqual(pointToStage({x: -3, y: 2.5}, 100, 100), {x: 0, y: 99});
    assert.deepEqual(pointToStage(undefined, 100, 100), {x: 0, y: 0});
});

test('overlay is gone before the agent screenshots again', () => {
    // EngineConfig.settle_ms defaults to 350; the ring must be fully faded by
    // then, so the visible + fade budget stays well under it.
    assert.ok(VISIBLE_MS + FADE_MS < 300);
});

test('labelFor trims and truncates long targets', () => {
    assert.equal(labelFor('  Compose button '), 'Compose button');
    assert.equal(labelFor(null), '');
    assert.equal(labelFor(42), '');
    assert.equal(labelFor(''), '');

    const long = labelFor('x'.repeat(100));
    assert.equal(long.length, 40);
    assert.ok(long.endsWith('…'));
    assert.ok(!labelFor('y'.repeat(40)).endsWith('…'));
});
