"use client";

import { Chat } from "@ai-sdk/react";
import { DefaultChatTransport, type UIMessage } from "ai";
import { createChatBook, dropChat, loadChat, saveChat } from "@/lib/chat-history";
import { compactMessages } from "@/lib/chat-compaction";
import { getChatApiUrl, selectedModelAtom } from "@/store/chat";
import { dashboardStore } from "@/store/provider";

function browserStore(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

/**
 * A chat's session is fixed when it is made, so its turns can't follow the view
 * elsewhere. It takes a generated id, not the session's name: `useChat` follows
 * a new chat by its id, and a session's name can start a second chat. It starts
 * from what was stored, and compacts and saves itself when a turn ends, since no
 * panel is watching a turn that ends while another session or side tab is on
 * screen.
 */
const book = createChatBook((chatId): Chat<UIMessage> => {
  const chat: Chat<UIMessage> = new Chat<UIMessage>({
    messages: loadChat(browserStore(), chatId) as UIMessage[],
    transport: new DefaultChatTransport({
      api: getChatApiUrl(),
      body: () => ({ session: chatId, model: dashboardStore.get(selectedModelAtom) }),
    }),
    onFinish: ({ messages }) => {
      if (!book.isCurrent(chatId, chat)) return;
      const compacted = compactMessages(messages);
      if (compacted) chat.messages = compacted;
      saveChat(browserStore(), chatId, compacted ?? messages);
    },
  });
  return chat;
});

export const chatFor = book.chatFor;

export function clearChatFor(chatId: string): void {
  dropChat(browserStore(), chatId);
}

/** The session is gone: its chat stops, and its name starts fresh. */
export function forgetChatFor(chatId: string): void {
  book.forget(chatId);
  clearChatFor(chatId);
}
