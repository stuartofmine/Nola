// SPDX-License-Identifier: AGPL-3.0-only
import { api } from './api';

/** How Nola answers in every chat. Core owns the styles and their names. */
export interface Answering {
    response_style: string;
    response_styles: { id: string; name: string }[];
    custom_instructions: string;
}

function checked(answer: Partial<Answering>): Answering {
    // An older computer does not know these.
    if (!Array.isArray(answer.response_styles) || typeof answer.response_style !== 'string') throw new Error('invalid_settings_response');
    return { response_style: answer.response_style, response_styles: answer.response_styles, custom_instructions: answer.custom_instructions ?? '' };
}

export const loadAnswering = async (signal?: AbortSignal) => checked(await api<Partial<Answering>>('/api/settings/assistant', { signal }));

export const saveAnswering = async (change: Partial<Pick<Answering, 'response_style' | 'custom_instructions'>>) =>
    checked(await api<Partial<Answering>>('/api/settings/assistant', { method: 'PATCH', body: JSON.stringify(change) }));
