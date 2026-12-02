import { afterEach, describe, expect, it } from 'vitest';
import { expectNoAxeViolations } from './axe';

/** Puts `html` into the page, as a render would, and returns its container. */
function page(html: string): HTMLElement {
  const container = document.createElement('div');
  container.innerHTML = html;
  document.body.append(container);
  return container;
}

describe('expectNoAxeViolations', () => {
  afterEach(() => document.body.replaceChildren());

  it('passes accessible markup', async () => {
    page('<main><button type="button">Generate</button></main>');
    await expect(expectNoAxeViolations()).resolves.toBeUndefined();
  });

  it('fails on a button with no accessible name, and says which', async () => {
    page('<main><button type="button" id="nameless"></button></main>');
    await expect(expectNoAxeViolations()).rejects.toThrow(/button-name .*\n {2}#nameless/);
  });

  it('fails on a field with no label', async () => {
    page('<main><input type="text" id="unlabelled"></main>');
    await expect(expectNoAxeViolations()).rejects.toThrow(/label .*\n {2}#unlabelled/);
  });

  it('leaves landmarks to page checks', async () => {
    page('<p>Text outside any landmark</p>');
    await expect(expectNoAxeViolations()).resolves.toBeUndefined();
    await expect(expectNoAxeViolations(document.body, { page: true })).rejects.toThrow(/^region /m);
  });

  it('checks only the element it is given', async () => {
    page('<main><button type="button"></button></main>');
    const clean = page('<p>Fine</p>');
    await expect(expectNoAxeViolations(clean)).resolves.toBeUndefined();
  });
});
