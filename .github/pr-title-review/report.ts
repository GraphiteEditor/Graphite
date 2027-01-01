// Comments on the PR with the title review's feedback, then posts the verdict as the commit status that approves the title.
// The decision was made from untrusted input, so the comment uses only this file's wording plus suggested titles inside code blocks.

import fs from "fs";
import {
	type Decision,
	type Issue,
	COMMENT_MARKER,
	DECISION_PATH,
	ISSUES,
	PASSING_OUTCOMES,
	RETRIED_OUTCOMES,
	codeBlock,
	describeError,
	github,
	inlineCode,
	listReviewComments,
	makeDecision,
	parseDecision,
	postStatus,
	readEvent,
	requireEnvironment,
	reviewKey,
} from "./shared.ts";

const ANNOTATIONS = {
	approved: "The PR title is approved",
	still_approved: "The PR title is approved",
	advised: "The PR title is approved, with notes in the PR's comments",
	overridden: "The PR title is accepted as an admin set it, with suggestions in the PR's comments",
	rejected: "The PR title needs revising, as the PR's comments explain",
	limited: "The PR title wasn't reviewed because of the daily limit",
	error: "The PR title couldn't be reviewed because of an error",
	unchanged: "The PR title's earlier review still stands, as the PR's comments explain",
	superseded: "The PR title changed during this run, so a newer run reviews it",
	unavailable: "The PR title couldn't be reviewed this time, so the next push or title edit tries again",
};

const repository = requireEnvironment("GITHUB_REPOSITORY");
const { number: pullRequestNumber, title, head } = readEvent().pull_request;

const decision = readDecision();
const retried = RETRIED_OUTCOMES.includes(decision.outcome);
const passed = PASSING_OUTCOMES.includes(decision.outcome);

// New feedback replaces earlier comments so the latest is at the bottom of the conversation, while carried-over and retried outcomes leave them be
if (decision.outcome !== "unchanged" && decision.outcome !== "still_approved" && !retried) {
	try {
		await replaceComments(decision);
	} catch (error) {
		console.log(`::warning::Updating the review's comments failed: ${describeError(error)}`);
	}
}

console.log(`::notice::${ANNOTATIONS[decision.outcome]}`);

// A newer run posts the status when the title changed during this one. Without a review key, the next push or title edit tries again.
if (decision.outcome !== "superseded") {
	const state = passed ? "success" : retried ? "error" : "failure";
	await postStatus(repository, head.sha, state, ANNOTATIONS[decision.outcome], retried ? undefined : reviewKey(pullRequestNumber, title));
}

function readDecision(): Decision {
	try {
		return parseDecision(JSON.parse(fs.readFileSync(DECISION_PATH, "utf8")), title) || makeDecision("unavailable");
	} catch {
		return makeDecision("unavailable");
	}
}

async function replaceComments(decision: Decision) {
	const comments = await listReviewComments(repository, pullRequestNumber);
	await Promise.all(comments.map(({ id }) => github("DELETE", `/repos/${repository}/issues/comments/${id}`)));

	if (decision.outcome !== "approved") await github("POST", `/repos/${repository}/issues/${pullRequestNumber}/comments`, { body: commentBody(decision) });
}

function commentBody(decision: Decision): string {
	if (decision.outcome === "limited") {
		const time = decision.retryAfter > 0 ? ` after ${new Date(decision.retryAfter).toISOString().slice(0, 16).replace("T", " ")} UTC` : " later";
		const limit = `${COMMENT_MARKER}\n**This PR's title wasn't reviewed** because of the daily limit on reviews. It can be reviewed again when the title is edited${time}.`;
		if (decision.suggestions.length === 0) return limit;

		return [limit, "The titles suggested earlier are still accepted right away when used exactly:", ...decision.suggestions.map(codeBlock)].join("\n\n");
	}

	if (decision.outcome === "error") {
		return `${COMMENT_MARKER}\n**This PR's title couldn't be reviewed** because of an error. It will be reviewed again when the title is edited, or when a maintainer re-runs this check.`;
	}

	const errors = decision.issues.filter(({ code }) => ISSUES[code].severity === "error");
	const warnings = decision.issues.filter(({ code }) => ISSUES[code].severity === "warning");
	const issues = [...(errors.length > 0 ? ["**Errors**", describeIssues(errors)] : []), ...(warnings.length > 0 ? ["**Warnings**", describeIssues(warnings)] : [])];
	const suggestions = decision.suggestions.length > 0 ? ["Suggested titles:", ...decision.suggestions.map(codeBlock)] : [];
	const footer = "<sub>Editing the title reviews it again.</sub>";

	// An admin's title stands, so its feedback is only advice
	if (decision.outcome === "overridden") {
		return [`${COMMENT_MARKER}\n**This PR's title is accepted** as an admin set it. The review would otherwise have noted:`, ...issues, ...suggestions].join("\n\n");
	}

	if (decision.outcome === "advised") {
		return [`${COMMENT_MARKER}\n**This PR's title passes this check**, but the review recommends revising it:`, ...issues, ...suggestions, footer].join("\n\n");
	}

	if (issues.length === 0) issues.push("- The title doesn't follow the project's conventions for titles.");
	return [`${COMMENT_MARKER}\n**This PR's title needs revising:**`, ...issues, ...suggestions, footer].join("\n\n");
}

// Each kind of issue once, followed by the parts of the title it's about and how the suggested titles correct them
function describeIssues(issues: Issue[]): string {
	const codes = [...new Set(issues.map(({ code }) => code))];

	return codes
		.map((code) => {
			const excerpts = issues
				.filter((issue) => issue.code === code && issue.excerpt)
				.map(({ excerpt, correction }) => `    - ${inlineCode(excerpt!)}${correction ? ` → ${inlineCode(correction)}` : ""}`);
			return [`- ${ISSUES[code].description}`, ...excerpts].join("\n");
		})
		.join("\n");
}
