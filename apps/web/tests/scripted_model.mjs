// A model that does exactly what the browser and terminal tests ask for, so the tests that need a
// tool call, a question or a short answer run without a model service. It runs as
// its own process, because the tests block their event loop while commands run.
// Set NOLA_E2E_LLAMA_PORT to use a real local model instead.
import http from 'node:http';

const textOf = content => typeof content === 'string' ? content : (content ?? []).map(part => part.text ?? '').join('');
const withoutReminders = text => text.replace(/<runtime_reminder.*?<\/runtime_reminder>/gs, '').trim();

function answer({ messages, tools = [] }) {
    const start = messages.findLastIndex(m => m.role === 'user' && withoutReminders(textOf(m.content)));
    const ask = withoutReminders(textOf(messages[start]?.content));
    const offered = new Set(tools.map(tool => tool.function.name));
    const result = messages.slice(start + 1).findLast(m => m.role === 'tool');
    if (result) {
        const raw = textOf(result.content);
        let value;
        try { value = JSON.parse(raw); } catch { /* Plain text. */ }
        const text = ['answer', 'response', 'reply', 'stdout', 'output', 'content'].map(key => value?.[key]).find(v => typeof v === 'string');
        return { text: (text ?? raw).trim().slice(0, 400) || '好的。' };
    }
    if (ask.includes('request_user_input') && offered.has('request_user_input')) {
        return { calls: [['request_user_input', {
            question: /问题为“([^”]+)”/.exec(ask)?.[1] ?? '请选择',
            options: [...ask.slice(ask.indexOf('选项')).matchAll(/“([^”]+)”/g)].map(match => match[1]),
        }]] };
    }
    const command = /command: `(.+?)`\. Wait/s.exec(ask)?.[1];
    if (command && offered.has('bash')) return { calls: [['bash', { command }]] };
    if (ask.includes('read_file tool twice')) {
        return { calls: [...ask.matchAll(/`([\w.]+\.txt)`/g)].map(match => ['read_file', { path: match[1] }]) };
    }
    if (ask.includes('ask_coordinator') && offered.has('ask_coordinator')) {
        return { calls: [['ask_coordinator', { question: /question '([^']+)'/.exec(ask)[1] }]] };
    }
    const pair = /请同时调用两次 (\w+) 工具/.exec(ask)?.[1];
    if (pair) return { calls: [...ask.matchAll(/传 (\{.+?\})/g)].map(match => [pair, JSON.parse(match[1])]) };
    if (ask.includes('numbers 1 to 60')) return { text: Array.from({ length: 60 }, (_, index) => index + 1).join(', ') };
    for (const rule of [/[仅只]回复[“「]([^”」]+)[”」]/g, /(?:Only reply|Reply with only) (\w+)/g, /Reply with the digit (\d)/g]) {
        const last = [...ask.matchAll(rule)].at(-1);
        if (last) return { text: last[1] };
    }
    return { text: '好的。' };
}

const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
let sequence = 0;

const server = http.createServer(async (request, response) => {
    const json = value => {
        response.writeHead(200, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify(value));
    };
    if (request.method === 'GET') return json({ object: 'list', data: [{ id: 'scripted-model', object: 'model' }] });
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const body = JSON.parse(Buffer.concat(chunks));
    const { text = '', calls = [] } = answer(body);
    const tool_calls = calls.map(([name, args], index) => ({
        index, id: 'call_' + ++sequence, type: 'function', function: { name, arguments: JSON.stringify(args) },
    }));
    const finish_reason = calls.length ? 'tool_calls' : 'stop';
    const prompt_tokens = Math.ceil(body.messages.reduce((sum, m) => sum + textOf(m.content).length, 0) / 3);
    const usage = { prompt_tokens, completion_tokens: text.length + 1, total_tokens: prompt_tokens + text.length + 1 };
    const head = { id: 'scripted', model: body.model };
    if (!body.stream) {
        const message = { role: 'assistant', content: text, ...(calls.length && { tool_calls }) };
        return json({ ...head, object: 'chat.completion', choices: [{ index: 0, message, finish_reason }], usage });
    }
    response.writeHead(200, { 'Content-Type': 'text/event-stream' });
    const send = (delta, finish = null, extra = {}) => response.write('data: ' + JSON.stringify({
        ...head, object: 'chat.completion.chunk', choices: [{ index: 0, delta, finish_reason: finish }], ...extra,
    }) + '\n\n');
    await pause(250);
    for (const part of text.match(/.{1,2}/gsu) ?? []) {
        send({ content: part });
        await pause(30);
    }
    if (calls.length) send({ tool_calls });
    send({}, finish_reason, { usage });
    response.end('data: [DONE]\n\n');
});
server.listen(0, '127.0.0.1', () => process.stdout.write(server.address().port + '\n'));
// The tests own this process. It must not outlive them.
process.stdin.resume().on('end', () => process.exit());
