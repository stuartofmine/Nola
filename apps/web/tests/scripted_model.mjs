// A model that does exactly what the browser and terminal tests ask for, so the tests that need a
// tool call, a question or a short answer run without a model service. It runs as
// its own process, because the tests block their event loop while commands run.
// Set NOLA_E2E_LLAMA_PORT to use a real local model instead.
import http from 'node:http';

const textOf = content => typeof content === 'string' ? content : (content ?? []).map(part => part.text ?? '').join('');
const withoutReminders = text => text.replace(/<runtime_reminder.*?<\/runtime_reminder>/gs, '').trim();

// A real model thinks aloud before a harder question.
const thinking = subject => ['先看清问题：' + subject + '。', '把已知的数量列出来，再逐项核对。', '换一种算法验证，结果一致。', '最后只说结论和依据。']
    .join('\n\n').repeat(2);
const places = ['河岸', '老街', '植物园', '旧书市', '天文台', '钟楼', '港口', '山脚步道'];

/** Longer answers, by a phrase in the question. `pace` is the pause between two pieces in milliseconds. */
const prepared = [
    ['发货清单.md', done => done
        ? { reasoning: thinking('三家门店一共要多少套'), text: '还需要补 **9 套**。\n\n三家门店共需 42 + 51 + 36 = 129 套，现有 120 套。' }
        : { reasoning: thinking('先读清单，才知道各店的数量'), text: '📦 我先核对各门店的订单。', calls: [['read_file', { path: '发货清单.md' }]] }],
    ['两种货不能混装', () => ({ reasoning: thinking('两种货分别需要几辆车'), text: '先用 3 辆车装完 23 箱 A，再用 2 辆车装 17 箱 B，一共 5 辆。' })],
    ['不能拆箱或跨店拼箱', () => ({ reasoning: thinking('五家门店各自的最低成本').repeat(6), text: '五家门店的总预算是 745 元。' })],
    ['32 个适合城市漫步的地点', () => ({ pace: 10, text: Array.from({ length: 32 }, (_, index) =>
        `${index + 1}. **${places[index % places.length]}** (Walk ${index + 1})：清早人少，适合慢慢走，沿路有树荫和长椅。`).join('\n') })],
    ['只输出一张 Markdown 表格', () => ({ pace: 45, text: ['| 地点 | 公里 | 分钟 |', '| :--- | :---: | ---: |',
        ...Array.from({ length: 12 }, (_, index) => `| ${index === 11 ? '有一百多年历史的市中心植物园南门' : places[index % places.length]} | ${index + 1} | ${(index + 1) * 12} |`)].join('\n') })],
];

function answer({ messages, tools = [] }) {
    const start = messages.findLastIndex(m => m.role === 'user' && withoutReminders(textOf(m.content)));
    const ask = withoutReminders(textOf(messages[start]?.content));
    const offered = new Set(tools.map(tool => tool.function.name));
    const result = messages.slice(start + 1).findLast(m => m.role === 'tool');
    const known = prepared.find(([phrase]) => ask.includes(phrase))?.[1];
    if (known) return known(result);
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
    for (const rule of [/[仅只]回复[“「]([^”」]+)[”」]/g, /(?:Only reply|Reply with only|Reply only with) (\w+)/g, /Reply with the digit (\d)/g]) {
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
    const { text = '', calls = [], reasoning = '', pace = 30 } = answer(body);
    const tool_calls = calls.map(([name, args], index) => ({
        index, id: 'call_' + ++sequence, type: 'function', function: { name, arguments: JSON.stringify(args) },
    }));
    const finish_reason = calls.length ? 'tool_calls' : 'stop';
    const prompt_tokens = Math.ceil(body.messages.reduce((sum, m) => sum + textOf(m.content).length, 0) / 3);
    const usage = { prompt_tokens, completion_tokens: text.length + 1, total_tokens: prompt_tokens + text.length + 1 };
    const head = { id: 'scripted', model: body.model };
    if (!body.stream) {
        const message = { role: 'assistant', content: text, ...(reasoning && { reasoning_content: reasoning }), ...(calls.length && { tool_calls }) };
        return json({ ...head, object: 'chat.completion', choices: [{ index: 0, message, finish_reason }], usage });
    }
    response.writeHead(200, { 'Content-Type': 'text/event-stream' });
    const send = (delta, finish = null, extra = {}) => response.write('data: ' + JSON.stringify({
        ...head, object: 'chat.completion.chunk', choices: [{ index: 0, delta, finish_reason: finish }], ...extra,
    }) + '\n\n');
    await pause(250);
    for (const [field, whole] of [['reasoning_content', reasoning], ['content', text]]) {
        for (const part of whole.match(/.{1,2}/gsu) ?? []) {
            send({ [field]: part });
            await pause(pace);
        }
    }
    if (calls.length) send({ tool_calls });
    send({}, finish_reason, { usage });
    response.end('data: [DONE]\n\n');
});
server.listen(0, '127.0.0.1', () => process.stdout.write(server.address().port + '\n'));
// The tests own this process. It must not outlive them.
process.stdin.resume().on('end', () => process.exit());
