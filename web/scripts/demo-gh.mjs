// The demo's `gh`: answers loom's GraphQL calls (the PR searches, the lineage call, the per-repo thread calls)
// and its few writes (issue and PR comments, issue view and close) from the data demo.mjs wrote. Never the network.
//
//   node demo-gh.mjs <data.json> <gh args...>
import { readFileSync } from 'node:fs';

const [dataPath, ...args] = process.argv.slice(2);
const data = JSON.parse(readFileSync(dataPath, 'utf8'));
const out = (v) => process.stdout.write(typeof v === 'string' ? `${v}\n` : JSON.stringify(v));
const fail = (msg) => {
  process.stderr.write(`demo gh: ${msg}\n`);
  process.exit(1);
};

function graphql(q) {
  if (q.includes('open: search(')) return { data: { open: { nodes: data.open }, done: { nodes: data.done } } };
  const one = q.match(/r0: repository\(owner: "([^"]+)", name: "([^"]+)"\) \{ nameWithOwner pullRequest\(number: (\d+)\)/);
  if (one) {
    const [, owner, name, n] = one;
    const found = [...data.open, ...data.done].find((p) => p.repository.nameWithOwner === `${owner}/${name}` && p.number === Number(n));
    return { data: { r0: { nameWithOwner: `${owner}/${name}`, pullRequest: found ?? null } } };
  }
  const repo = q.match(/repo: repository\(owner: "[^"]+", name: "([^"]+)"\)/);
  if (repo) return { data: { repo: data.threads[repo[1]] ?? {} } };

  const answer = {};
  for (const [, alias, who, login] of q.matchAll(/(p\d+[ab]): search\(query: "is:issue [^"]*?(author|assignee):([\w-]+)/g)) {
    const nodes = Object.values(data.issues).filter((i) =>
      who === 'author' ? i.author.login === login : i.assignees.nodes.some((a) => a.login === login),
    );
    answer[alias] = { nodes };
  }
  if (/o0: search\(query: "is:issue/.test(q)) answer.o0 = { nodes: Object.values(data.issues) };
  for (const [, alias, owner, name, n] of q.matchAll(/(l\d+): repository\(owner: "([^"]+)", name: "([^"]+)"\) \{ issue\(number: (\d+)\)/g)) {
    answer[alias] = { issue: data.issues[`${owner}/${name}#${n}`] ?? null };
  }
  for (const [, alias, owner, name, sha] of q.matchAll(/(c\d+): repository\(owner: "([^"]+)", name: "([^"]+)"\) \{ nameWithOwner object\(oid: "([0-9a-f]+)"\)/g)) {
    answer[alias] = { nameWithOwner: `${owner}/${name}`, object: { oid: sha, checkSuites: { nodes: data.suites[sha] ?? [] } } };
  }
  return { data: answer };
}

const [cmd, sub, target] = args;
if (cmd === 'api' && sub === 'graphql') {
  const q = args.find((a) => a.startsWith('query='));
  if (!q) fail('no query');
  out(graphql(q.slice('query='.length)));
} else if ((cmd === 'issue' || cmd === 'pr') && sub === 'comment') {
  readFileSync(0, 'utf8');
  out(`${target}#issuecomment-${Date.now()}`);
} else if (cmd === 'issue' && sub === 'view') {
  out('OPEN');
} else if (cmd === 'issue' && sub === 'close') {
  out(target);
} else {
  fail(args.join(' '));
}
