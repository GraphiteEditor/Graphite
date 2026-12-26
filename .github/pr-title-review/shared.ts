// Shared by the PR title review's three steps: `gather.ts` and `report.ts`, which use the GitHub token,
// and `review.ts`, which holds the review service's API key without a GitHub token

import crypto from "crypto";
import fs from "fs";
import path from "path";

// Problems the review may find in a title, each shown in the comment exactly as written here, since it can't add wording of its own.
// Errors break hard rules and fail the check when a suggested title fixes them, while warnings never fail it.
export const ISSUES = {
	typo: { severity: "error", description: "A word is misspelled." },
	grammar: { severity: "error", description: "The title has a grammatical mistake." },
	oxford_comma: { severity: "error", description: 'A list of three or more is missing the comma before its "and" or "or".' },
	british_spelling: { severity: "error", description: 'A word uses British spelling rather than American, like "behaviour" for "behavior".' },
	missing_hyphen: { severity: "error", description: 'A compound modifier is missing its hyphen, like "delta based" for "delta-based".' },
	capitalization: {
		severity: "error",
		description: 'A word is capitalized incorrectly. Titles use sentence case, with proper nouns and names capitalized, like "Vello", "WGPU", "the Pen tool", or "the Shift key".',
	},
	trailing_period: { severity: "error", description: "The title ends with a period." },
	commit_prefix: { severity: "error", description: 'The title has a prefix like "feat:". Only "Desktop:" and the new node form are allowed.' },
	issue_number: { severity: "error", description: "The title contains an issue or PR number. GitHub appends the PR number when merging." },
	emoji_or_tag: { severity: "error", description: 'The title contains an emoji or a tag like "[WIP]".' },
	node_name_unquoted: { severity: "error", description: "A node name isn't in single quotes, like 'Combine Paths'." },
	new_node_form: { severity: "error", description: "This PR mainly adds nodes, so the title should take the form \"New node: 'Name'\", or \"New nodes: 'X', 'Y', and 'Z'\" for several." },
	verb_not_imperative: {
		severity: "error",
		description: 'The title doesn\'t begin with an imperative verb like "Add" or "Fix". It uses past tense ("Added"), third person ("Adds"), or a noun phrase instead.',
	},
	inaccurate: { severity: "error", description: "The title claims something the changes in this PR don't do." },
	too_vague: { severity: "warning", description: "The title is too vague to tell what the change does." },
	lists_changes: { severity: "warning", description: "The title strings together too many unrelated changes to read as a headline." },
	describes_mechanism: {
		severity: "warning",
		description: "The title describes how the change is implemented. It should say what the change gives users, or developers for an internal change.",
	},
	verb_is_user_action: { severity: "warning", description: 'The opening verb names something a user does (like "Drag"), so the title reads as an instruction to the user.' },
	missing_desktop_prefix: { severity: "warning", description: 'Most of this PR\'s changes are in the desktop app, so the title should begin with "Desktop:".' },
} as const satisfies Record<string, { severity: "error" | "warning"; description: string }>;
export type IssueCode = keyof typeof ISSUES;

// Issues found by the review's own checks rather than the model
export const CHECKED_ISSUES: readonly IssueCode[] = ["missing_desktop_prefix"];

// One problem the review found, optionally pointing at the part of the title it's about and how a suggested title corrects it
export type Issue = { code: IssueCode; excerpt?: string; correction?: string };

// The "still_approved" and "unchanged" outcomes keep the verdict of an earlier run for the same title, which passed or failed.
// An "overridden" outcome passes a title that the review would have rejected, since one of the repository's admins set it on someone else's PR.
// An "advised" outcome passes a title with only warnings, or with errors that none of the suggested titles could fix within the conventions.
export const OUTCOMES = ["approved", "still_approved", "advised", "overridden", "rejected", "limited", "error", "unchanged", "superseded", "unavailable"] as const;
export type Outcome = (typeof OUTCOMES)[number];

// Outcomes that say nothing lasting about the title, so the next run for the same title tries again rather than carrying the failure over.
// An "unavailable" review failed before anything was paid for, unlike an "error".
export const RETRIED_OUTCOMES: readonly Outcome[] = ["superseded", "unavailable"];
export const PASSING_OUTCOMES: readonly Outcome[] = ["approved", "still_approved", "advised", "overridden"];

export type Decision = {
	outcome: Outcome;
	issues: Issue[];
	suggestions: string[];
	// For a limited outcome, when a title edit can be reviewed again (in milliseconds since the Unix epoch), or 0 if unknown
	retryAfter: number;
};

// What `gather.ts` hands to `review.ts`: either a decision already made without a review, or the messages to review.
// The suggestions message, without the PR's changes, compares the title with the previous review's suggestions when there are any.
export type TitleReview = { title: string; userMessage: string; suggestionsMessage?: string; passesRegardless?: boolean; mostlyDesktop?: boolean };
export type ReviewRequest = { decision: Decision } | TitleReview;

export type PullRequestEvent = {
	action: string;
	// The fields that an "edited" action changed
	changes?: { title?: { from: string } };
	// The commit a "synchronize" action's push replaced as the PR's latest
	before?: string;
	// Whoever opened, retitled, or pushed to the PR
	sender: { login: string };
	pull_request: {
		number: number;
		title: string;
		user: { login: string };
		author_association: string;
		changed_files: number;
		head: { ref: string; sha: string };
		base: { repo: { default_branch: string } };
	};
};

export type IssueComment = { id: number; body?: string; user: { login: string; type: string } | null };

export const COMMENT_MARKER = "<!-- pr-title-review -->";

// The only prefixes before a colon that a title may begin with
const ALLOWED_PREFIX = /^(Desktop|New nodes?): /;
const EXCERPT_LENGTH_LIMIT = 60;

export function requireEnvironment(name: string): string {
	const value = process.env[name];
	if (!value) throw new Error(`The ${name} environment variable is missing`);
	return value;
}

export function readEvent(): PullRequestEvent {
	return JSON.parse(fs.readFileSync(requireEnvironment("GITHUB_EVENT_PATH"), "utf8"));
}

// Files passed between the steps, in the runner's temporary directory, which the PR's content never reaches as code
export const REQUEST_PATH = path.join(requireEnvironment("RUNNER_TEMP"), "pr-title-review-request.json");
export const DECISION_PATH = path.join(requireEnvironment("RUNNER_TEMP"), "pr-title-review-decision.json");

export function makeDecision(outcome: Outcome, details?: Partial<Decision>): Decision {
	return { outcome, issues: [], suggestions: [], retryAfter: 0, ...details };
}

export async function github<T>(method: string, path: string, body?: unknown): Promise<T> {
	// Only reads are retried, since a repeated write could post a comment twice
	const attempts = method === "GET" ? 3 : 1;

	for (let attempt = 1; ; attempt++) {
		const response = await fetch(`${process.env.GITHUB_API_URL || "https://api.github.com"}${path}`, {
			method,
			headers: {
				Accept: "application/vnd.github+json",
				Authorization: `Bearer ${requireEnvironment("GITHUB_TOKEN")}`,
				"X-GitHub-Api-Version": "2022-11-28",
				"User-Agent": "graphite-pr-title-review",
			},
			body: body === undefined ? undefined : JSON.stringify(body),
		}).catch(() => undefined);

		if (response?.status === 204) return undefined as T;
		if (response?.ok) return (await response.json()) as T;

		const temporary = !response || response.status >= 500;
		if (!temporary || attempt >= attempts) throw new Error(`GitHub's API ${response ? `responded with status ${response.status}` : "couldn't be reached"} for ${method} ${path.split("?")[0]}`);

		await new Promise((resolve) => setTimeout(resolve, 2000 * attempt));
	}
}

export async function githubPaginate<T>(path: string, maxPages: number): Promise<T[]> {
	const separator = path.includes("?") ? "&" : "?";
	const items: T[] = [];

	for (let page = 1; page <= maxPages; page++) {
		const pageItems = await github<T[]>("GET", `${path}${separator}per_page=100&page=${page}`);
		items.push(...pageItems);
		if (pageItems.length < 100) break;
	}

	return items;
}

// Keeps each known issue once, with its excerpt only if it's quoted from the title, and its correction only if one of the suggested titles makes it
export function sanitizeIssues(issues: unknown, title: string, suggestions: string[]): Issue[] {
	if (!Array.isArray(issues)) return [];

	const sanitized = new Map<string, Issue>();
	for (let i = 0; i < issues.length; i++) {
		const { code, excerpt, correction } = (issues[i] || {}) as Record<string, unknown>;
		if (typeof code !== "string" || !Object.hasOwn(ISSUES, code)) continue;

		const quotedExcerpt = quote(excerpt, (text) => title.includes(text));
		const madeCorrection = quotedExcerpt && quote(correction, (text) => text !== quotedExcerpt && suggestions.some((suggestion) => suggestion.includes(text)));

		const issue: Issue = { code: code as IssueCode, ...(quotedExcerpt && { excerpt: quotedExcerpt }), ...(madeCorrection && { correction: madeCorrection }) };
		sanitized.set(JSON.stringify(issue), issue);
	}

	// An issue without an excerpt is dropped when another of the same kind points at the part of the title it's about
	const issuesWithExcerpts = [...sanitized.values()].filter((issue) => issue.excerpt);
	return [...sanitized.values()].filter((issue) => issue.excerpt || !issuesWithExcerpts.some(({ code }) => code === issue.code));
}

// Keeps up to three suggested titles that each read as one plain headline, without links or mentions
export function sanitizeSuggestions(suggestions: unknown, currentTitle?: string): string[] {
	if (!Array.isArray(suggestions)) return [];

	const cleaned = suggestions
		.filter((suggestion): suggestion is string => typeof suggestion === "string")
		.map(cleanText)
		.filter((suggestion) => /^[\p{Lu}'"]/u.test(suggestion) && !/[.!?]\s+\p{Lu}/u.test(suggestion) && !/:\/\/|www\.|@/i.test(suggestion))
		.filter((suggestion) => !/^[^\s:]+: /.test(suggestion) || ALLOWED_PREFIX.test(suggestion))
		.filter((suggestion) => suggestion !== currentTitle?.trim());

	return [...new Set(cleaned)].slice(0, 3);
}

// A short piece of text from the review's response, kept only if it passes the check
function quote(text: unknown, check: (text: string) => boolean): string | undefined {
	if (typeof text !== "string") return undefined;

	const cleaned = cleanText(text);
	return cleaned.length > 0 && cleaned.length <= EXCERPT_LENGTH_LIMIT && check(cleaned) ? cleaned : undefined;
}

// Control and invisible formatting characters (like bidirectional overrides) become spaces before whitespace is collapsed
function cleanText(text: string): string {
	return text
		.replace(/[\p{Cc}\p{Cf}]/gu, " ")
		.replace(/\s+/g, " ")
		.trim();
}

// Validates a decision read from a file, since its issues and suggestions came from the review's response
export function parseDecision(value: unknown, title: string): Decision | undefined {
	if (typeof value !== "object" || value === null) return undefined;

	const { outcome, issues, suggestions, retryAfter } = value as Record<string, unknown>;
	if (typeof outcome !== "string" || !(OUTCOMES as readonly string[]).includes(outcome)) return undefined;

	const sanitizedSuggestions = sanitizeSuggestions(suggestions);
	return {
		outcome: outcome as Outcome,
		issues: sanitizeIssues(issues, title, sanitizedSuggestions),
		suggestions: sanitizedSuggestions,
		retryAfter: typeof retryAfter === "number" && Number.isFinite(retryAfter) ? retryAfter : 0,
	};
}

// The check that PRs show. It's a commit status rather than the workflow run's own result,
// since GitHub emails whoever triggered a failed run, which would repeat on every push to a PR whose title needs revising.
export const STATUS_CONTEXT = "PR Title Approval";
export type StatusState = "pending" | "success" | "failure" | "error";
type CommitStatus = { state: StatusState; context: string; target_url: string | null; creator: { login: string } | null };

// Statuses with a review key hold a lasting verdict, which later commits carry over while the key stays the same
export async function postStatus(repository: string, commit: string, state: StatusState, description: string, key?: string) {
	const run = `${requireEnvironment("GITHUB_SERVER_URL")}/${repository}/actions/runs/${requireEnvironment("GITHUB_RUN_ID")}`;
	await github("POST", `/repos/${repository}/statuses/${commit}`, { state, context: STATUS_CONTEXT, description, target_url: key ? `${run}#${key}` : run });
}

// This workflow's statuses on a commit, newest first, without any that someone else posted under the same name
export async function listStatuses(repository: string, commit: string): Promise<{ state: StatusState; key: string | undefined }[]> {
	const statuses = await github<CommitStatus[]>("GET", `/repos/${repository}/commits/${commit}/statuses?per_page=100`);
	return statuses
		.filter(({ context, creator }) => context === STATUS_CONTEXT && creator?.login === "github-actions[bot]")
		.map(({ state, target_url }) => ({ state, key: target_url?.split("#")[1] }));
}

// Identifies a PR's title along with the rules it was reviewed under, so a verdict lapses when either changes
export function reviewKey(pullRequestNumber: number, title: string): string {
	return crypto.createHash("sha256").update(JSON.stringify([pullRequestNumber, title, readGuidelines(), ISSUES])).digest("hex").slice(0, 16);
}

export function readGuidelines(): string {
	return fs.readFileSync(path.join(import.meta.dirname, "guidelines.md"), "utf8").trim();
}

// This workflow's comments on a PR, oldest first
export async function listReviewComments(repository: string, pullRequestNumber: number): Promise<IssueComment[]> {
	const comments = await githubPaginate<IssueComment>(`/repos/${repository}/issues/${pullRequestNumber}/comments`, 30);
	return comments.filter(isReviewComment);
}

// Only comments by GitHub Actions count, since anyone could post one that imitates the marker
function isReviewComment(comment: IssueComment): boolean {
	return comment.user?.login === "github-actions[bot]" && comment.user.type === "Bot" && comment.body?.startsWith(COMMENT_MARKER) === true;
}

// Nothing in a code block renders as a link, mention, image, or HTML, and readers get a copy button
export function codeBlock(text: string): string {
	const backtickRuns = text.match(/`+/g) || [];
	const longestRun = Math.max(0, ...backtickRuns.map((run) => run.length));
	const fence = "`".repeat(Math.max(3, longestRun + 1));

	return `${fence}text\n${text}\n${fence}`;
}

// Inline code renders no link, mention, image, or HTML, and padding keeps a backtick at either end from joining the fence
export function inlineCode(text: string): string {
	const backtickRuns = text.match(/`+/g) || [];
	const longestRun = Math.max(0, ...backtickRuns.map((run) => run.length));
	const fence = "`".repeat(longestRun + 1);

	return `${fence} ${text} ${fence}`;
}

// The suggested titles in a review comment, from the code blocks that `codeBlock` writes
export function readSuggestions(commentBody: string): string[] {
	const blocks = commentBody.replace(/\r\n/g, "\n").matchAll(/^(`{3,})text\n(.*)\n\1$/gm);
	return sanitizeSuggestions([...blocks].map((match) => match[2]));
}

// Makes a message safe to print as one log line, where a line break followed by `::` would start a workflow command
export function singleLine(message: string): string {
	return message.replace(/\s+/g, " ").trim();
}

export function describeError(error: unknown): string {
	return singleLine(error instanceof Error ? error.message : String(error));
}
