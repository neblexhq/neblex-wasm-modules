# Put limits on what an AI agent can do, with a decision table

An agent with a refund tool can issue any refund the tool allows. Which tools an agent gets is set in its configuration. Limits on the values in a call, such as "refunds over 500 need a team lead", belong in the tool itself, written where the people who own the policy can read and change them.

In Neblex, an agent's tool can be a flow. Make the first step of that flow a **Rules** step: a decision table that checks each proposed call and answers one of three ways.

- `allow`: the call goes through.
- `needs_approval`: a person decides first.
- `deny`: the call stops, and the agent gets the reason so it can explain it to the user.

No module is needed: Rules and Branch are built-in steps.

## The decision table

The tool flow gets the agent's arguments (action, amount, reason, customer tier) and the role of the person the agent acts for. With hit policy **first**, the rules are checked in order and the first match decides:

| # | When | Decision | Reason |
|---|---|---|---|
| 1 | `action` is not `issue_refund` or `add_credit` | deny | this tool only issues refunds and credits |
| 2 | `amount` over 5,000 | deny | over the 5,000 hard limit |
| 3 | `reason` is empty | deny | a reason for the customer is required |
| 4 | `actor_role` is not `support_lead` and `amount` over 500 | needs_approval | over 500 needs a support lead |
| 5 | `customer_tier` is `enterprise` | needs_approval | enterprise accounts need a second person |
| 6 | anything else | allow | within policy |

Put the hard denials first and the default `allow` last. The matching rule sets `decision` and adds its reason to `_rules`; denials also set `_rejected` and `_reject_reason`.

The Rules step in the flow definition:

```json
{ "Rules": {
  "hit_policy": "first",
  "mode": "annotate",
  "rules": [
    { "when": { "left": "action", "op": "not_in", "right": ["issue_refund", "add_credit"] },
      "set": { "decision": "deny" }, "reason": "this tool only issues refunds and credits", "reject": true },
    { "when": { "left": "amount", "op": "gt", "right": 5000 },
      "set": { "decision": "deny" }, "reason": "over the 5,000 hard limit", "reject": true },
    { "when": { "left": "reason", "op": "is_empty" },
      "set": { "decision": "deny" }, "reason": "a reason for the customer is required", "reject": true },
    { "when": { "all": [ { "left": "actor_role", "op": "ne", "right": "support_lead" },
                         { "left": "amount", "op": "gt", "right": 500 } ] },
      "set": { "decision": "needs_approval" }, "reason": "over 500 needs a support lead" },
    { "when": { "left": "customer_tier", "op": "eq", "right": "enterprise" },
      "set": { "decision": "needs_approval" }, "reason": "enterprise accounts need a second person" },
    { "when": { "left": "action", "op": "exists" },
      "set": { "decision": "allow" }, "reason": "within policy" }
  ]
} }
```

A **Branch** step on `decision` then sends each call on:

- `allow`: to the connector step that issues the refund.
- `needs_approval`: to a person, for example a Form step, with the call and the reason. The agent is told the request is waiting for approval.
- otherwise (`deny`): back to the agent with `_reject_reason`.

## What it decides

| Proposed call | Decision | Reason |
|---|---|---|
| Agent, refund 120, damaged item | allow | within policy |
| Agent, refund 900 | needs_approval | over 500 needs a support lead |
| Team lead, refund 900 | allow | within policy |
| Team lead, refund 8,000 | deny | over the 5,000 hard limit |
| Agent, `delete_customer` | deny | this tool only issues refunds and credits |
| Agent, credit 20, no reason | deny | a reason for the customer is required |
| Agent, credit 50, enterprise customer | needs_approval | enterprise accounts need a second person |

## Why a decision table and not the prompt

- **The model can't talk its way past it.** A prompt that says "never refund more than 5,000" is a request; a rule in the flow is enforced, whatever the conversation says.
- **The same call always gets the same answer**, with its reason, so every decision can be explained later.
- **The policy owners can read and change it.** It's a table in the flow, not code and not prompt wording.
- **It asks a person only when the values call for it.** Marking a tool to need confirmation on every call is all or nothing.

## Doing it yourself

Outside a platform, the same pattern is a check at the start of each tool handler that returns allow, deny or needs approval, plus a place to park calls while a person decides and a log of every decision. Policy engines such as Cedar or Open Policy Agent help once many tools and roles share one policy. For a handful of tools, a decision table per tool is simpler to keep current.

## Related modules

- [grounding-checker](../grounding-checker) checks what an agent says against its sources before the answer goes out.
- [text-redline](../text-redline) shows an approver exactly what an agent changed in a text.
- [decision-table](../decision-table) evaluates tables in the open JDM format, when the rules are kept outside the flow.
