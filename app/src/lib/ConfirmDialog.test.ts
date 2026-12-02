import { fireEvent, render, screen } from '@testing-library/svelte';
import { describe, expect, it, vi } from 'vitest';
import { expectNoAxeViolations } from '../test/axe';
import ConfirmHarness from '../test/ConfirmHarness.svelte';

/** Renders the harness and opens the dialog from its button, as a keyboard user would. */
async function openDialog(props: { passReturnFocus?: boolean } = {}) {
  const onconfirm = vi.fn();
  const oncancel = vi.fn();
  render(ConfirmHarness, { onconfirm, oncancel, ...props });
  const opener = screen.getByRole('button', { name: 'Clean up' });
  opener.focus();
  await fireEvent.click(opener);
  const dialog = await screen.findByRole('alertdialog', { name: 'Delete 3 files?' });
  const cancel = screen.getByRole('button', { name: 'Cancel' });
  await vi.waitFor(() => expect(document.activeElement).toBe(cancel));
  return { onconfirm, oncancel, opener, dialog, cancel };
}

const closed = () => expect(screen.queryByRole('alertdialog')).toBeNull();

describe('ConfirmDialog', () => {
  it('opens as an alert dialog with focus on Cancel, and axe finds nothing', async () => {
    const { dialog } = await openDialog();
    expect(dialog.getAttribute('aria-describedby')).toBeTruthy();
    expect(
      screen.getByText('They go to the trash, and the tool can’t bring them back.'),
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Delete files' })).toBeTruthy();
    await expectNoAxeViolations();
  });

  it('closes on Esc without running anything, and gives focus back', async () => {
    const { onconfirm, oncancel, opener, cancel } = await openDialog();
    await fireEvent.keyDown(cancel, { key: 'Escape' });
    await vi.waitFor(closed);
    expect(onconfirm).not.toHaveBeenCalled();
    expect(oncancel).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it('closes on Cancel without running anything, and gives focus back', async () => {
    const { onconfirm, oncancel, opener, cancel } = await openDialog();
    await fireEvent.click(cancel);
    await vi.waitFor(closed);
    expect(onconfirm).not.toHaveBeenCalled();
    expect(oncancel).toHaveBeenCalledTimes(1);
    await vi.waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it('wraps Shift+Tab from Cancel to Confirm when WebKitGTK sends it with an unidentified key', async () => {
    const { cancel } = await openDialog();
    await fireEvent.keyDown(cancel, { key: 'Unidentified', code: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Delete files' }));
  });

  it('stays open on a click outside it', async () => {
    const { onconfirm, oncancel } = await openDialog();
    await fireEvent.pointerDown(document.body);
    await fireEvent.pointerUp(document.body);
    await fireEvent.click(document.body);
    expect(screen.getByRole('alertdialog')).toBeTruthy();
    expect(onconfirm).not.toHaveBeenCalled();
    expect(oncancel).not.toHaveBeenCalled();
  });

  it('runs the action once on Confirm, even on a double click, and gives focus back', async () => {
    const { onconfirm, oncancel, opener } = await openDialog();
    const confirm = screen.getByRole('button', { name: 'Delete files' });
    await fireEvent.click(confirm);
    await fireEvent.click(confirm);
    await vi.waitFor(closed);
    expect(onconfirm).toHaveBeenCalledTimes(1);
    expect(oncancel).not.toHaveBeenCalled();
    await vi.waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it('runs again only after it is opened again', async () => {
    const { onconfirm, opener } = await openDialog();
    await fireEvent.click(screen.getByRole('button', { name: 'Delete files' }));
    await vi.waitFor(closed);
    await fireEvent.click(opener);
    await fireEvent.click(await screen.findByRole('button', { name: 'Delete files' }));
    await vi.waitFor(closed);
    expect(onconfirm).toHaveBeenCalledTimes(2);
  });

  it('gives focus to returnFocus when the click that opened it focused nothing', async () => {
    const onconfirm = vi.fn();
    render(ConfirmHarness, { onconfirm, passReturnFocus: true });
    const opener = screen.getByRole('button', { name: 'Clean up' });
    // WebKit on macOS leaves focus where it was when a button is clicked.
    (document.activeElement as HTMLElement | null)?.blur();
    await fireEvent.click(opener);
    const cancel = await screen.findByRole('button', { name: 'Cancel' });
    await fireEvent.click(cancel);
    await vi.waitFor(closed);
    await vi.waitFor(() => expect(document.activeElement).toBe(opener));
  });
});
