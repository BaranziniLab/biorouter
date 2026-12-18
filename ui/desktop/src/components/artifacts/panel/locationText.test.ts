import { describe, expect, it } from 'vitest';
import { pathParts, shortAddress } from './locationText';

describe('pathParts', () => {
  it('starts at the working folder’s name for a path inside it', () => {
    expect(pathParts('/Users/ana/work/proj/analysis/fit.R', '/Users/ana/work/proj')).toEqual([
      'proj',
      'analysis',
      'fit.R',
    ]);
    expect(pathParts('/Users/ana/work/proj/', '/Users/ana/work/proj')).toEqual(['proj']);
  });

  it('starts at ~ for one under the home folder, and at / for any other', () => {
    expect(pathParts('/Users/ana/data/a.csv', '/Users/ana/proj', '/Users/ana')).toEqual([
      '~',
      'data',
      'a.csv',
    ]);
    expect(pathParts('/opt/a.csv', null, '/Users/ana')).toEqual(['/opt', 'a.csv']);
    expect(pathParts('/')).toEqual(['/']);
  });

  it('reads a Windows path', () => {
    expect(pathParts('C:\\work\\proj\\a.csv', 'C:\\work\\proj')).toEqual(['proj', 'a.csv']);
    expect(pathParts('D:\\data\\a.csv', 'C:\\work')).toEqual(['D:', 'data', 'a.csv']);
    expect(pathParts('\\\\lab\\share\\a.csv')).toEqual(['\\\\lab', 'share', 'a.csv']);
  });
});

describe('shortAddress', () => {
  it.each([
    ['https://www.ucsf.edu/', 'ucsf.edu'],
    ['https://pubmed.ncbi.nlm.nih.gov/38912345/?x=1#a', 'pubmed.ncbi.nlm.nih.gov/38912345'],
    ['http://localhost:8888/lab', 'localhost:8888/lab'],
    ['https://de.wikipedia.org/wiki/M%C3%BCnchen', 'de.wikipedia.org/wiki/München'],
    ['about:blank', 'about:blank'],
    ['nothing', 'nothing'],
  ])('%s', (url, shown) => {
    expect(shortAddress(url)).toBe(shown);
  });
});
