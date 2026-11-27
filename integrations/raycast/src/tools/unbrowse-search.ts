import { createNodeClient } from "../lib/client";

type Input = {
  /** Search keyword, site domain, or capability to match against local and network routes. */
  query?: string;
};

/**
 * Search learned local and network Unbrowse API routes (`GET /v1/routes`).
 */
export default async function unbrowseSearch(input: Input) {
  const { client } = createNodeClient();
  const routes = await client.searchRoutes(input.query ?? "");
  return {
    count: routes.length,
    routes: routes.slice(0, 25),
  };
}
