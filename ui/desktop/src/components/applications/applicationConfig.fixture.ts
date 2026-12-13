import type { Plugin } from 'esbuild';

export const applicationConfig: Plugin = {
  name: 'applications-config',
  setup(build) {
    build.onResolve({ filter: /\/ConfigContext$/ }, () => ({
      path: 'ConfigContext',
      namespace: 'fixture',
    }));
    build.onLoad({ filter: /.*/, namespace: 'fixture' }, () => ({
      contents: `export const useConfig = () => ({ extensionsList: [] });`,
    }));
  },
};
