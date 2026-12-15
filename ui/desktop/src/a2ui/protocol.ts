export const VERSION = '1.0';
export const CATALOG_ID = 'biorouter:science:v1';
export const MIME = 'application/vnd.a2ui+json';

export type Component = { id: string; component: string; [key: string]: unknown };
export type Surface = {
  surfaceId: string;
  catalogId: string;
  components: Map<string, Component>;
  dataModel: unknown;
};

export type RendererAction = {
  version: typeof VERSION;
  action: {
    name: string;
    surfaceId: string;
    sourceComponentId: string;
    timestamp: string;
    context: Record<string, unknown>;
    userMessage?: string;
  };
};

export type Delivery = 'submit' | 'draft';
// Only the host’s explicit follow-up controls select a delivery. A false
// result leaves their editor open with the person's unsent message.
export type Prompt = (message: string, event: RendererAction, mode?: Delivery) => boolean | void;
export type ScientificProps = {
  component: Component;
  ask: (question: string, context?: Record<string, unknown>) => void;
  readOnly: boolean;
  /** A row of controls under it moves what it shows. */
  moves?: boolean;
};
