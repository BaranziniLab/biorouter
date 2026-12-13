import { Fragment } from 'react';
import { settingsPageRedirect } from './settingsSections';

const destinations = [
  ['Skills', 'skillsCapability'],
  ['Knowledge', 'knowledgeCapability'],
  ['Dictionary', '/dictionary'],
  ['Applications', 'applicationDrafterCapability'],
  ['Extensions', 'extensionManagerCapability'],
  ['Crew', 'crewCapability'],
  ['Models', 'defaultModel'],
];

export default function CapabilityPageLinks() {
  return (
    <p className="br-settings-note">
      {destinations.map(([label, route], index) => (
        <Fragment key={route}>
          {index === 0 ? '' : index === destinations.length - 1 ? ' and ' : ', '}
          <a href={`#${settingsPageRedirect(route) ?? route}`}>{label}</a>
        </Fragment>
      ))}
      {' are set on their own pages.'}
    </p>
  );
}
