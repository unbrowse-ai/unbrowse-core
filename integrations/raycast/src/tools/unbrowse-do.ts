import { createNodeClient } from "../lib/client";

type Input = {
  /** Natural-language goal to accomplish on a website (e.g., "Find top stories about Swift on Hacker News"). */
  goal: string;
  /** Optional target website URL (e.g., "https://news.ycombinator.com"). */
  url?: string;
};

/**
 * Accomplish a web goal using the local Unbrowse node's browserless API routes (`POST /v1/do`).
 */
export default async function unbrowseDo(input: Input) {
  const { client } = createNodeClient();
  return client.doGoal(input.goal, input.url);
}
