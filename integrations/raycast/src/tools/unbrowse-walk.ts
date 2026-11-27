import { createNodeClient } from "../lib/client";

type Input = {
  /** The http:// or https:// URL to walk and learn API routes from. */
  url: string;
  /** Optional goal describing what action or data to focus on while walking the page. */
  goal?: string;
};

/**
 * Walk a webpage with the local Unbrowse node to discover reusable API routes (`POST /v1/walk`).
 */
export default async function unbrowseWalk(input: Input) {
  const { client } = createNodeClient();
  return client.walkPage(input.url, input.goal);
}
