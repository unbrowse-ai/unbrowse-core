import { createNodeClient } from "../lib/client";

/**
 * List active signed-in website sessions stored on the local Unbrowse node (`POST /owner/sessions`).
 */
export default async function unbrowseSessions() {
  const { client } = createNodeClient();
  const sessions = await client.sessions();
  return {
    count: sessions.length,
    sessions,
  };
}
