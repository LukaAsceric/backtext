import { describe, expect, it } from 'vitest';
import { parseContactFromEmail } from '../lib/emailParser';

describe('parseContactFromEmail', () => {
  it('derives first name, last name, full name and company from corporate email', () => {
    expect(parseContactFromEmail('clara.novak@velox-labs.io')).toEqual({
      firstName: 'Clara',
      lastName: 'Novak',
      fullName: 'Clara Novak',
      company: 'Velox Labs',
    });
  });

  it('preserves hyphenated first names and handles underscores & umlauts', () => {
    expect(parseContactFromEmail('anna-lena.müller@siemens-energy.de')).toEqual({
      firstName: 'Anna-Lena',
      lastName: 'Müller',
      fullName: 'Anna-Lena Müller',
      company: 'Siemens Energy',
    });
    expect(parseContactFromEmail('tobias_richter@acme-ai.co.uk')).toEqual({
      firstName: 'Tobias',
      lastName: 'Richter',
      fullName: 'Tobias Richter',
      company: 'Acme AI',
    });
  });

  it('skips company for personal webmail domains and strips +alias tags', () => {
    expect(parseContactFromEmail('luka.asceric+test@gmail.com')).toEqual({
      firstName: 'Luka',
      lastName: 'Asceric',
      fullName: 'Luka Asceric',
      company: '',
    });
    expect(parseContactFromEmail('max.meier@gmx.de')).toEqual({
      firstName: 'Max',
      lastName: 'Meier',
      fullName: 'Max Meier',
      company: '',
    });
  });

  it('keeps company for generic role addresses without fabricating a person name', () => {
    expect(parseContactFromEmail('kontakt@nordwerk.de')).toEqual({
      firstName: '',
      lastName: '',
      fullName: '',
      company: 'Nordwerk',
    });
  });
});
