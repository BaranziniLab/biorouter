import { useLocation, useNavigate } from 'react-router-dom';
import ProviderSettings from './ProviderSettingsPage';
import type { ViewOptions } from '../../../utils/navigationUtils';

/**
 * `#/configure-providers`: the provider catalog outside onboarding.
 *
 * W2-PRV-5. Opened from a chat's model picker ("Use other provider"), the
 * catalog is a detour: it goes back where it came from (`returnTo`), and the
 * model chosen after a setup here is chosen for that chat (`resumeSessionId`,
 * with its tier for the picker's pre-flight). It used to land on the Models
 * tab of Settings with no way back, and set the model every new chat starts on.
 * Opened from anywhere else it behaves as before, and Back goes to the Models
 * page (`/models`), where the chat models it lists now live.
 *
 * T3-SH-2. Opened from a chat not sent yet, which has no session to resume,
 * the chat is named by its tab (`heldChatTabId`): the model chosen here is held
 * for that chat, exactly as its own picker holds one, and the model new chats
 * start on changes only if "Also use for new chats" is ticked.
 */
export default function ConfigureProvidersRoute() {
  const navigate = useNavigate();
  const location = useLocation();
  const from = (location.state ?? {}) as ViewOptions;
  const returnTo = from.returnTo;
  const goBack = () => (returnTo ? navigate(returnTo) : navigate('/models'));

  return (
    <div className="w-screen h-screen bg-background-default">
      <ProviderSettings
        onClose={goBack}
        isOnboarding={false}
        chatSessionId={from.resumeSessionId ?? null}
        chatPrivacyTier={from.privacyTier}
        heldChatTabId={from.resumeSessionId ? null : (from.heldChatTabId ?? null)}
        onProviderLaunched={returnTo ? () => navigate(returnTo) : undefined}
      />
    </div>
  );
}
