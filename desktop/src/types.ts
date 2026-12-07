export type Status = 'recording' | 'completed' | 'interrupted';

export interface Conversation {
    id: number;
    created_at: string;
    ended_at: string | null;
    status: Status;
    title: string | null;
    is_teams: boolean;
    playbook_id: string | null;
    who: string | null;
}

export interface Turn {
    id: number;
    source: 'mic' | 'system';
    item_id: string;
    text: string;
    speaker: string | null;
    spoken_at: string | null;
    created_at: string;
}

export interface BriefPerson {
    name: string;
    role?: string;
    company?: string;
    notes?: string;
    side?: 'us' | 'them';
}

/** What Clueless should know about one meeting, prepared by Claude before it starts. */
export interface Brief {
    id: number;
    title: string;
    starts_at: string | null;
    meeting_url: string | null;
    meeting_type: string;
    goal: string;
    outcome: string | null;
    people: BriefPerson[];
    background: string | null;
    questions: string[];
    topics: string[];
    close: string[];
    cautions: string[];
    sources: string[];
    conversation_id: number | null;
    updated_at: string | null;
}

export interface Playbook {
    id?: string;
    name: string;
    description: string | null;
    prompt: string;
    discover: string[];
    always: string[];
    close: string[];
    is_system: boolean;
    usage_count: number;
}

export type Stage = 'discover' | 'show' | 'close';

export interface PlanStep {
    id: string;
    stage: Stage;
    text: string;
    because: string | null;
    done: boolean;
    added_turn_id: number | null;
    done_turn_id: number | null;
}

export type FactKind = 'pain' | 'cost' | 'deadline' | 'decision' | 'team' | 'commitment';

export interface Fact {
    id: string;
    kind: FactKind;
    text: string;
    who: string | null;
    turn_id: number;
}

export interface Suggestion {
    id: string;
    say: string;
    key: string | null;
    why: string;
    step_id: string | null;
    source: string | null;
    answers_turn_id: number | null;
}

export interface LiveState {
    conversation_id: number;
    playbook_id: string;
    playbook_name: string;
    plan: PlanStep[];
    biggest_step_id: string | null;
    now: Suggestion | null;
    facts: Fact[];
    people: string[];
    todos: string[];
    through_turn_id: number | null;
}

export interface Moment {
    turn_id: number | null;
    title: string;
    detail: string;
    note: string | null;
}

export interface Review {
    title: string;
    who: string | null;
    summary: string;
    next: string;
    moments: Moment[];
    customer: { intent: string; stage: string; engagement: number; sentiment: string };
    pains: string[];
    topics: string[];
    coach: {
        verdict: string;
        try_next: string;
        try_next_key: string | null;
        work_on: { turn_id: number | null; what: string; why: string; better: string }[];
        went_well: { turn_id: number | null; what: string; why: string }[];
        questions: { asked: number; open: number };
        objections: string;
        next_step: string;
    };
    plan: PlanStep[];
}

export interface Todo {
    id: number;
    conversation_id: number;
    conversation_title: string | null;
    text: string;
    done: boolean;
    tool: { server_label: string; name: string; connection: string } | null;
}

export interface Approval {
    request_id: string;
    server_label: string;
    tool_name: string;
    arguments: string;
    status: string;
}

export interface Connection {
    name: string;
    server_label: string;
    server_url: string;
    allowed_tools: string[];
    read_only_tools: string[];
    is_enabled: boolean;
    has_authorization: boolean;
}

export interface DiscoveredTool {
    name: string;
    read_only: boolean;
}

export interface ActiveCall {
    conversation_id: number;
    playbook_id: string | null;
    started_at: string;
}

export interface TurnEvent {
    conversation_id: number;
    turn: Turn;
}

export interface PartialEvent {
    conversation_id: number;
    source: 'mic' | 'system';
    item_id: string;
    text: string;
    speaker: string | null;
}

export interface StatusEvent {
    source: string;
    state: string;
    message: string | null;
}

export type Route =
    | { name: 'home' }
    | { name: 'calls' }
    | { name: 'call'; id: number; tab?: CallTab; turnId?: number | null }
    | { name: 'playbooks' }
    | { name: 'settings'; section?: SettingsSection };

export type CallTab = 'summary' | 'coach' | 'transcript' | 'notes';
export type SettingsSection = 'general' | 'openai' | 'connections' | 'privacy' | 'appearance';
