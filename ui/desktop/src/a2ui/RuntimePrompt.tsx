import {
  createContext,
  forwardRef,
  useContext,
  useLayoutEffect,
  useMemo,
  useState,
  type ComponentPropsWithoutRef,
  type ReactNode,
} from 'react';
import { Button } from '../components/ui/button';
import { A2UIFrame } from './A2UIFrame';
import { CATALOG_ID, VERSION, type Component, type RendererAction, type Surface } from './protocol';

// This vocabulary is private to the native ActionRequired cards. There is deliberately no
// function that accepts a wire message, a draft event, or an externally supplied dispatch id.
type RuntimeAction =
  | 'allow_once'
  | 'allow_session'
  | 'always_allow'
  | 'deny'
  | 'cancel'
  | 'submit'
  | 'save'
  | 'saveAnyway'
  | 'retry'
  | 'dismiss'
  | 'install'
  | 'toggleTerminal'
  | 'openDownloadPage'
  | 'signIn'
  | 'openVault';

type RuntimeEvent = RendererAction & { action: { name: RuntimeAction } };

let nextSurface = 0;

function localPrompt(title: string) {
  const question = { id: 'question', component: 'Text', text: title };
  const root = { id: 'root', component: 'Column', children: [question.id] };
  const surface: Surface = {
    surfaceId: 'runtime-' + ++nextSurface,
    catalogId: CATALOG_ID,
    components: new Map<string, Component>([
      [root.id, root],
      [question.id, question],
    ]),
    dataModel: {},
  };

  // Each mounted control owns its component objects. A callback retained after unmount or
  // replacement cannot address a different control with the same action name.
  function mount(component: Component, child?: Component) {
    root.children.push(component.id);
    surface.components.set(component.id, component);
    if (child) surface.components.set(child.id, child);
    return () => {
      root.children = root.children.filter((id) => id !== component.id);
      surface.components.delete(component.id);
      if (child) surface.components.delete(child.id);
    };
  }
  return { surface, question, mount };
}

const RuntimeContext = createContext<ReturnType<typeof localPrompt> | null>(null);

/** Only native runtime cards mount this provider. Model surfaces never receive the context. */
export function RuntimePrompt({ title, children }: { title: string; children: ReactNode }) {
  const [prompt] = useState(() => localPrompt(title));
  return (
    <RuntimeContext.Provider value={prompt}>
      <A2UIFrame compact title={prompt.question.text}>
        {children}
      </A2UIFrame>
    </RuntimeContext.Provider>
  );
}

export type RuntimeField = { id: string; label: string } & (
  | { component: 'TextField' | 'CheckBox' }
  | { component: 'ChoicePicker'; options: Array<{ value: string; label: string }> }
);

/** Bind the public field descriptions only. Validation, defaults and entered values stay native. */
export function useRuntimeFields(fields: RuntimeField[]) {
  const prompt = useContext(RuntimeContext);
  useLayoutEffect(() => {
    if (!prompt) return;
    const remove = fields.map((field) => prompt.mount(field));
    return () => remove.forEach((dispose) => dispose());
  }, [prompt, fields]);
}

export function useRuntimeButton(name: RuntimeAction, label: string) {
  const prompt = useContext(RuntimeContext);
  const { button, text } = useMemo(() => {
    const text = { id: name + '-label', component: 'Text', text: label };
    const button = { id: name, component: 'Button', child: text.id, action: { event: { name } } };
    return { button, text };
  }, [name, label]);
  useLayoutEffect(() => prompt?.mount(button, text), [prompt, button, text]);

  // Use a closure over this exact, locally constructed Button. Never resolve an action sent
  // by an agent. In particular the event carries neither form data nor any proof of consent.
  function press(onPress: (event: RuntimeEvent) => void) {
    if (!prompt || prompt.surface.components.get(button.id) !== button) return;
    onPress({
      version: VERSION,
      action: {
        name: button.action.event.name,
        surfaceId: prompt.surface.surfaceId,
        sourceComponentId: button.id,
        timestamp: new Date().toISOString(),
        context: {},
      },
    });
  }
  return { button, label: text.text, press };
}

type RuntimeButtonProps = Omit<
  ComponentPropsWithoutRef<typeof Button>,
  'onClick' | 'children' | 'asChild' | 'action'
> & {
  action: RuntimeAction;
  children: string;
  onPress: (event: RuntimeEvent) => void;
};

export const RuntimeButton = forwardRef<HTMLButtonElement, RuntimeButtonProps>(
  ({ action, children, onPress, type = 'button', ...props }, ref) => {
    const control = useRuntimeButton(action, children);
    return (
      <Button
        {...props}
        ref={ref}
        type={type}
        data-a2ui-component={control.button.component}
        onClick={() => {
          if (!props.disabled) control.press(onPress);
        }}
      >
        {control.label}
      </Button>
    );
  }
);
RuntimeButton.displayName = 'RuntimeButton';
