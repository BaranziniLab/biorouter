import { useState } from 'react';
import { useConfig } from '../ConfigContext';
import { checkProvider, type ProviderDetails } from '../../api';
import { checkCandidateCredentials } from '../settings/providers/modal/subcomponents/handlers/DefaultSubmitHandler';
import { Button } from '../ui/button';
import { Disclosure } from '../ui/disclosure';
import { Field } from '../ui/field';
import { Input } from '../ui/input';
import { Note } from '../ui/note';
import { Spinner } from '../ui/spinner';
import { institutionalCopy } from './copy';
import { useViewPrimaryVariant } from './viewPrimary';

interface InstitutionalSetupCardProps {
  /** Which gateway the row that opened this form is. */
  flavor: VersaFlavor;
  /** The row's provider, whose setup fields carry the endpoint and version defaults. */
  provider?: ProviderDetails;
  onSuccess: (provider: string) => void;
  onStartTesting?: () => void;
}

export type VersaFlavor = 'azure' | 'bedrock';

// Versa Bedrock's own keys are the only ones `versa_bedrock.rs` reads. This card used to write
// `AWS_ENDPOINT_URL_BEDROCK` and `AWS_REGION`, which belong to the PUBLIC Amazon Bedrock card: the
// write marked that card Configured and replaced its region, and the public provider took UCSF's
// gateway as its endpoint.
//
// ⚠ No deployment, deliberately. `versa_azure` posts each model to its own deployment
// (`VERSA_AZURE_DEPLOYMENTS` in versa_azure.rs), so the model a chat selects chooses it. A
// `VERSA_AZURE_DEPLOYMENT_NAME` that names a catalog deployment is ignored, and any other value pins
// EVERY model to that one deployment while the chat still shows the model it selected. The daemon
// places that key Hidden, and this card offers no box for it.
//
// The endpoint and API version start from the defaults the daemon serves with the provider's setup
// fields (`providers/setup_fields.rs`), which takes them from `versa_azure.rs` and
// `versa_bedrock.rs` themselves. This card used to keep its own copy of each.

/** The default the daemon serves for `key` in `provider`'s setup, or empty. */
function servedDefault(provider: ProviderDetails | undefined, key: string): string {
  return provider?.metadata.config_keys?.find((field) => field.name === key)?.default ?? '';
}

/**
 * The rows this form sets up, and which gateway each one is: the `BIOROUTER_PROVIDER` value each
 * branch of `handleSubmit` writes.
 *
 * ⚠ Exported so the provider catalog can ask *this form* which rows open it, rather than keeping
 * a second table mapping an institution to a setup form. The catalog groups by institution from
 * the daemon's affiliation payload; a gateway not in this table simply opens no bespoke form, which
 * is the correct outcome: a form written for UCSF's Versa endpoints must not be offered for another
 * institution's gateway.
 *
 * The ROW is the selector (vision FR-R1-6 / FR-S-6). The Institutional tab used to list "Versa
 * API Azure" and "Versa API Bedrock" as rows that opened the Configure dialog, and under them a
 * second, unheaded form whose segmented control chose between the same two: two paths, on two
 * surfaces, for one setup. Each row now opens this form in place, for its own gateway.
 */
export const INSTITUTIONAL_SETUP_FLAVOR: Readonly<Record<string, VersaFlavor>> = {
  versa_azure: 'azure',
  versa_bedrock: 'bedrock',
};
export const INSTITUTIONAL_SETUP_PROVIDER_IDS: readonly string[] = Object.keys(
  INSTITUTIONAL_SETUP_FLAVOR
);

export default function InstitutionalSetupCard({
  flavor,
  provider,
  onSuccess,
  onStartTesting,
}: InstitutionalSetupCardProps) {
  const { upsert } = useConfig();
  const [bedrockAccessKey, setBedrockAccessKey] = useState('');
  const [bedrockSecretKey, setBedrockSecretKey] = useState('');
  const [azureApiKey, setAzureApiKey] = useState('');
  const [bedrockEndpoint, setBedrockEndpoint] = useState(() =>
    servedDefault(provider, 'VERSA_BEDROCK_ENDPOINT')
  );
  const [bedrockRegion, setBedrockRegion] = useState(() =>
    servedDefault(provider, 'VERSA_BEDROCK_REGION')
  );
  const [azureEndpoint, setAzureEndpoint] = useState(() =>
    servedDefault(provider, 'VERSA_AZURE_ENDPOINT')
  );
  const [azureApiVersion, setAzureApiVersion] = useState(() =>
    servedDefault(provider, 'VERSA_AZURE_API_VERSION')
  );
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);

  const hasKeys =
    flavor === 'bedrock'
      ? bedrockAccessKey.trim().length > 0 && bedrockSecretKey.trim().length > 0
      : azureApiKey.trim().length > 0;
  const canSubmit = !isLoading && hasKeys;
  const saveVariant = useViewPrimaryVariant(hasKeys);

  const handleSubmit = async () => {
    if (!canSubmit) return;
    onStartTesting?.();
    setIsLoading(true);
    setError(null);

    try {
      // W2-PRV-2: the credentials are checked as candidates BEFORE anything is
      // saved, so a pair or key the check refuses never replaces a working one.
      // (Versa has no live model listing, so today the check can only build the
      // provider with them; it is the order that the save now keeps.)
      if (flavor === 'bedrock') {
        await checkCandidateCredentials('versa_bedrock', {
          VERSA_BEDROCK_ACCESS_KEY_ID: bedrockAccessKey.trim(),
          VERSA_BEDROCK_SECRET_ACCESS_KEY: bedrockSecretKey.trim(),
        });
        // Settings before credentials: a daemon that cannot prove a person
        // refuses to move the endpoint, and a refusal then saves no key.
        // A setting left empty is not written: the provider then uses its own default.
        if (bedrockEndpoint.trim()) {
          await upsert('VERSA_BEDROCK_ENDPOINT', bedrockEndpoint.trim(), false);
        }
        if (bedrockRegion.trim()) {
          await upsert('VERSA_BEDROCK_REGION', bedrockRegion.trim(), false);
        }
        await upsert('VERSA_BEDROCK_ACCESS_KEY_ID', bedrockAccessKey.trim(), true);
        await upsert('VERSA_BEDROCK_SECRET_ACCESS_KEY', bedrockSecretKey.trim(), true);
        await checkProvider({ body: { provider: 'versa_bedrock' }, throwOnError: true });
        await upsert('BIOROUTER_PROVIDER', 'versa_bedrock', false);
        onSuccess('versa_bedrock');
      } else {
        await checkCandidateCredentials('versa_azure', {
          VERSA_AZURE_API_KEY: azureApiKey.trim(),
        });
        if (azureEndpoint.trim()) {
          await upsert('VERSA_AZURE_ENDPOINT', azureEndpoint.trim(), false);
        }
        if (azureApiVersion.trim()) {
          await upsert('VERSA_AZURE_API_VERSION', azureApiVersion.trim(), false);
        }
        await upsert('VERSA_AZURE_API_KEY', azureApiKey.trim(), true);
        await checkProvider({ body: { provider: 'versa_azure' }, throwOnError: true });
        await upsert('BIOROUTER_PROVIDER', 'versa_azure', false);
        onSuccess('versa_azure');
      }
    } catch (e) {
      // The daemon's refusal arrives as its body text, not an `Error`, and it
      // is the sentence that says what is wrong.
      const said =
        e instanceof Error ? e.message : typeof e === 'string' && e.trim() ? e.trim() : null;
      setError(said ? institutionalCopy.refused(said) : institutionalCopy.refusedPlain);
    } finally {
      setIsLoading(false);
    }
  };

  return (
    <div className="min-w-0">
      {flavor === 'azure' ? (
        <Field id="versa-azure-api-key" label={institutionalCopy.apiKey}>
          <Input
            type="password"
            value={azureApiKey}
            onChange={(e) => setAzureApiKey(e.target.value)}
            disabled={isLoading}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && canSubmit) handleSubmit();
            }}
          />
        </Field>
      ) : (
        <div className="flex flex-col gap-3">
          <Field id="versa-bedrock-access-key" label={institutionalCopy.accessKeyId}>
            <Input
              type="password"
              value={bedrockAccessKey}
              onChange={(e) => setBedrockAccessKey(e.target.value)}
              disabled={isLoading}
            />
          </Field>
          <Field id="versa-bedrock-secret-key" label={institutionalCopy.secretAccessKey}>
            <Input
              type="password"
              value={bedrockSecretKey}
              onChange={(e) => setBedrockSecretKey(e.target.value)}
              disabled={isLoading}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && canSubmit) handleSubmit();
              }}
            />
          </Field>
        </div>
      )}

      {/* The two overrides most people never touch. The config key each one writes is machine
          text, so it sits behind the label's InfoTip rather than being the label. */}
      <Disclosure
        label={institutionalCopy.advanced}
        summary={
          flavor === 'azure' ? institutionalCopy.azureSummary : institutionalCopy.bedrockSummary
        }
        open={advancedOpen}
        onOpenChange={setAdvancedOpen}
        className="mt-3"
      >
        <div className="flex flex-col gap-3 pt-2">
          {flavor === 'azure' ? (
            <>
              <Field
                id="versa-azure-endpoint"
                label={institutionalCopy.endpoint}
                info={institutionalCopy.savedAs('VERSA_AZURE_ENDPOINT')}
              >
                <Input
                  machine
                  type="text"
                  value={azureEndpoint}
                  onChange={(e) => setAzureEndpoint(e.target.value)}
                  disabled={isLoading}
                />
              </Field>
              <Field
                id="versa-azure-api-version"
                label={institutionalCopy.apiVersion}
                info={institutionalCopy.savedAs('VERSA_AZURE_API_VERSION')}
              >
                <Input
                  machine
                  type="text"
                  value={azureApiVersion}
                  onChange={(e) => setAzureApiVersion(e.target.value)}
                  disabled={isLoading}
                />
              </Field>
            </>
          ) : (
            <>
              <Field
                id="versa-bedrock-endpoint"
                label={institutionalCopy.endpoint}
                info={institutionalCopy.savedAs('VERSA_BEDROCK_ENDPOINT')}
              >
                <Input
                  machine
                  type="text"
                  value={bedrockEndpoint}
                  onChange={(e) => setBedrockEndpoint(e.target.value)}
                  disabled={isLoading}
                />
              </Field>
              <Field
                id="versa-bedrock-region"
                label={institutionalCopy.region}
                info={institutionalCopy.savedAs('VERSA_BEDROCK_REGION')}
              >
                <Input
                  machine
                  type="text"
                  value={bedrockRegion}
                  onChange={(e) => setBedrockRegion(e.target.value)}
                  disabled={isLoading}
                />
              </Field>
            </>
          )}
        </div>
      </Disclosure>

      {/* One verb, on the 32px rung, and it keeps its words while it works: a bare spinner left
          the button with no name and half its width (FR-S-6, FR-R1-11). Secondary until the keys
          it needs are in, coral once it can act: Public's "Detect provider" rule, so the catalog
          has one look for a primary that is not ready yet (FR-R2-5). Disabled coral was a pale
          coral in light and a muddy brown in dark. Secondary too while another open panel in the
          tab holds the view's one coral button (FR-R5-2). */}
      <div className="mt-4 flex flex-wrap items-center gap-2">
        <Button
          variant={saveVariant}
          onClick={handleSubmit}
          disabled={!canSubmit}
          data-testid="institutional-connect"
        >
          {isLoading ? (
            <>
              <Spinner size={14} />
              {institutionalCopy.connecting}
            </>
          ) : (
            institutionalCopy.connect
          )}
        </Button>
      </div>

      {error && (
        <Note tone="danger" role="alert" className="mt-3">
          {error}
        </Note>
      )}
    </div>
  );
}
