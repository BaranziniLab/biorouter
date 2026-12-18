import { createContext } from 'react';

/** Where a figure is drawn: in the chat's answer, or in the side panel, which has more room. */
export const FigurePlaceContext = createContext<'chat' | 'panel'>('chat');
