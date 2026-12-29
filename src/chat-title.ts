/**
 * The start of a text as the title of a conversation. It never ends in half an
 * emoji: the host can't read such a title and would refuse the whole message.
 */
export const chatTitle = (text: string) => [...text].slice(0, 48).join("");
