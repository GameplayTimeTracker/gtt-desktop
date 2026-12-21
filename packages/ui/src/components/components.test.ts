import { mount } from '@vue/test-utils'
import { afterEach, describe, expect, it } from 'vitest'
import { defineComponent, h, nextTick, ref } from 'vue'
import TrashIcon from '../icons/trash.svg?component'
import ConfirmDialog from './ConfirmDialog.vue'
import EmptyState from './EmptyState.vue'
import { fileKindOf } from './fileKind'
import FileTypeIcon from './FileTypeIcon.vue'
import IconButton from './IconButton.vue'
import InfoTip from './InfoTip.vue'
import ModalDialog from './ModalDialog.vue'
import SectionNav from './SectionNav.vue'
import SegmentedControl from './SegmentedControl.vue'
import ShowMoreButton from './ShowMoreButton.vue'
import { useShortList } from './useShortList'

afterEach(() => {
  document.body.innerHTML = ''
})

describe('fileKindOf', () => {
  it.each([
    ['screens/shot_001.PNG', 'image'],
    ['C:\\saves\\slot1.sav', 'data'],
    ['profile/settings.ini', 'config'],
    ['game.json', 'config'],
    ['logs/output.log', 'text'],
    ['backup.tar.gz', 'archive'],
    ['README', 'unknown'],
    ['.hidden', 'unknown'],
    ['trailing.', 'unknown'],
    ['weird.xyz', 'unknown'],
  ])('%s is %s', (path, kind) => {
    expect(fileKindOf(path)).toBe(kind)
  })
})

describe('FileTypeIcon', () => {
  it('is decoration with the kind of the file', () => {
    const wrapper = mount(FileTypeIcon, { props: { path: 'a/b/c.webp' } })
    expect(wrapper.attributes('aria-hidden')).toBe('true')
    expect(wrapper.attributes('data-kind')).toBe('image')
  })
})

describe('IconButton', () => {
  it('has the label as its name and its tooltip, and passes listeners to the button', async () => {
    let clicks = 0
    const wrapper = mount(IconButton, {
      props: { label: 'Delete snapshot', icon: TrashIcon },
      attrs: { onClick: () => clicks++, 'aria-expanded': 'false' },
    })
    const button = wrapper.get('button')
    expect(button.attributes('aria-label')).toBe('Delete snapshot')
    expect(button.attributes('type')).toBe('button')
    expect(button.attributes('aria-expanded')).toBe('false')
    expect(wrapper.get('.tooltip').text()).toBe('Delete snapshot')
    expect(wrapper.get('.tooltip').attributes('aria-hidden')).toBe('true')
    await button.trigger('click')
    expect(clicks).toBe(1)
  })

  it('is a link for a download', () => {
    const wrapper = mount(IconButton, {
      props: { label: 'Download zip', icon: TrashIcon, href: '/x.zip', download: 'x.zip' },
    })
    expect(wrapper.find('button').exists()).toBe(false)
    expect(wrapper.get('a').attributes()).toMatchObject({
      href: '/x.zip',
      download: 'x.zip',
      'aria-label': 'Download zip',
    })
  })

  it('draws the quiet edge and can be disabled', () => {
    const wrapper = mount(IconButton, {
      props: { label: 'Rename', icon: TrashIcon, variant: 'quiet', disabled: true },
    })
    expect(wrapper.get('button').classes()).toContain('icon-btn--quiet')
    expect(wrapper.get('button').attributes('disabled')).toBeDefined()
  })
})

describe('InfoTip', () => {
  it('describes its button with the help text, and opens on a click until Escape', async () => {
    const wrapper = mount(InfoTip, {
      props: { label: 'About Program path' },
      slots: { default: 'The full path of the program.' },
    })
    const button = wrapper.get('button')
    const tip = wrapper.get('[role="tooltip"]')
    expect(button.attributes('aria-label')).toBe('About Program path')
    expect(button.attributes('aria-describedby')).toBe(tip.attributes('id'))
    expect(tip.text()).toBe('The full path of the program.')
    expect(tip.attributes('data-open')).toBe('false')
    await button.trigger('click')
    expect(tip.attributes('data-open')).toBe('true')
    await button.trigger('keydown', { key: 'Escape' })
    expect(tip.attributes('data-open')).toBe('false')
  })
})

describe('ModalDialog', () => {
  const Host = defineComponent({
    props: { busy: { type: Boolean, default: false } },
    emits: ['closed'],
    setup(props, { emit }) {
      const open = ref(false)
      return () =>
        h('div', [
          h('button', { id: 'opener', onClick: () => (open.value = true) }, 'Open'),
          open.value
            ? h(
                ModalDialog,
                {
                  title: 'Restore a snapshot',
                  busy: props.busy,
                  onClose: () => {
                    open.value = false
                    emit('closed')
                  },
                },
                {
                  default: () => h('p', 'Body'),
                  actions: () => [
                    h('button', { id: 'first' }, 'First'),
                    h('button', { id: 'chosen', 'data-autofocus': '' }, 'Chosen'),
                  ],
                },
              )
            : null,
        ])
    },
  })

  it('is a labelled modal that takes the focus, closes on Escape and gives the focus back', async () => {
    const wrapper = mount(Host, { attachTo: document.body })
    const opener = wrapper.get('#opener')
    ;(opener.element as HTMLButtonElement).focus()
    await opener.trigger('click')
    await nextTick()
    await nextTick()
    const dialog = wrapper.get('[role="dialog"]')
    expect(dialog.attributes('aria-modal')).toBe('true')
    const title = dialog.get('h2')
    expect(dialog.attributes('aria-labelledby')).toBe(title.attributes('id'))
    expect(document.activeElement?.id).toBe('chosen')

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await nextTick()
    expect(wrapper.emitted('closed')).toHaveLength(1)
    expect(wrapper.find('[role="dialog"]').exists()).toBe(false)
    expect(document.activeElement?.id).toBe('opener')
    wrapper.unmount()
  })

  it('keeps Tab inside itself', async () => {
    const wrapper = mount(Host, { attachTo: document.body })
    await wrapper.get('#opener').trigger('click')
    await nextTick()
    await nextTick()
    ;(document.getElementById('chosen') as HTMLButtonElement).focus()
    const tab = new KeyboardEvent('keydown', { key: 'Tab', cancelable: true })
    document.dispatchEvent(tab)
    expect(tab.defaultPrevented).toBe(true)
    expect(document.activeElement?.id).toBe('first')
    wrapper.unmount()
  })

  it('ignores Escape while busy', async () => {
    const wrapper = mount(Host, { props: { busy: true }, attachTo: document.body })
    await wrapper.get('#opener').trigger('click')
    await nextTick()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await nextTick()
    expect(wrapper.emitted('closed')).toBeUndefined()
    wrapper.unmount()
  })
})

describe('ConfirmDialog', () => {
  it('starts on Cancel, and has the negative button for a negative action', async () => {
    const wrapper = mount(ConfirmDialog, {
      props: { title: 'Delete the game?', confirmLabel: 'Delete', negative: true },
      slots: { default: 'Its sessions stay.' },
      attachTo: document.body,
    })
    await nextTick()
    await nextTick()
    const [cancel, confirm] = wrapper.findAll('button')
    expect(document.activeElement).toBe(cancel!.element)
    expect(confirm!.text()).toBe('Delete')
    expect(confirm!.classes()).toContain('btn--negative')
    await confirm!.trigger('click')
    await cancel!.trigger('click')
    expect(wrapper.emitted('confirm')).toHaveLength(1)
    expect(wrapper.emitted('cancel')).toHaveLength(1)
    wrapper.unmount()
  })

  it('shows the error of the last try, and disables both buttons while busy', () => {
    const wrapper = mount(ConfirmDialog, {
      props: { title: 'Revoke?', confirmLabel: 'Revoke', busy: true, error: 'No connection.' },
    })
    expect(wrapper.get('[role="alert"]').text()).toBe('No connection.')
    for (const button of wrapper.findAll('button'))
      expect(button.attributes('disabled')).toBeDefined()
  })
})

describe('SegmentedControl', () => {
  it('is a named group where the chosen option is pressed', async () => {
    const wrapper = mount(SegmentedControl, {
      props: {
        label: 'Range',
        options: [
          { value: 'week', label: 'Week' },
          { value: 'month', label: 'Month' },
        ],
        modelValue: 'week',
        'onUpdate:modelValue': (value: string) => wrapper.setProps({ modelValue: value }),
      },
    })
    expect(wrapper.attributes()).toMatchObject({ role: 'group', 'aria-label': 'Range' })
    const [week, month] = wrapper.findAll('button')
    expect(week!.attributes('aria-pressed')).toBe('true')
    expect(month!.attributes('aria-pressed')).toBe('false')
    await month!.trigger('click')
    expect(month!.attributes('aria-pressed')).toBe('true')
    expect(week!.attributes('aria-pressed')).toBe('false')
  })
})

describe('EmptyState', () => {
  it('shows the title, the hint and the action', () => {
    const wrapper = mount(EmptyState, {
      props: { icon: TrashIcon, title: 'The trash is empty' },
      slots: { default: 'Deleted snapshots wait here.', action: '<button>Back</button>' },
    })
    expect(wrapper.get('.empty-state__title').text()).toBe('The trash is empty')
    expect(wrapper.text()).toContain('Deleted snapshots wait here.')
    expect(wrapper.find('button').exists()).toBe(true)
  })
})

describe('useShortList and ShowMoreButton', () => {
  const List = defineComponent({
    props: { count: { type: Number, required: true } },
    setup(props) {
      const list = ref<HTMLElement | null>(null)
      const short = useShortList(() => Array.from({ length: props.count }, (_, i) => i), list)
      return () => [
        h(
          'ul',
          { ref: list },
          short.visible.value.map((item, index) =>
            h(
              'li',
              { key: item, class: { 'short-list__faded': index === short.fadedIndex.value } },
              `${item}`,
            ),
          ),
        ),
        short.hiddenCount.value > 0
          ? h(ShowMoreButton, { hidden: short.hiddenCount.value, onExpand: short.expand })
          : null,
      ]
    },
  })

  it('shows 5 items, fades the 5th, and names the button with the hidden count', () => {
    const w = mount(List, { props: { count: 8 } })
    expect(w.findAll('li').map((li) => li.text())).toEqual(['0', '1', '2', '3', '4'])
    expect(w.findAll('li.short-list__faded').map((li) => li.text())).toEqual(['4'])
    const more = w.get('button')
    expect(more.attributes('aria-label')).toBe('Show 3 more')
    expect(more.attributes('aria-expanded')).toBe('false')
  })

  it('shows the rest on "+", with the focus on the first item that was hidden', async () => {
    const w = mount(List, { props: { count: 8 }, attachTo: document.body })
    await w.get('button').trigger('click')
    await nextTick()
    expect(w.findAll('li')).toHaveLength(8)
    expect(w.find('li.short-list__faded').exists()).toBe(false)
    expect(w.find('button').exists()).toBe(false)
    expect(document.activeElement).toBe(w.findAll('li')[5]!.element)
    // It stays open when the items change.
    await w.setProps({ count: 12 })
    expect(w.findAll('li')).toHaveLength(12)
    w.unmount()
  })

  it('shows 5 items or fewer in full, with no button', () => {
    const w = mount(List, { props: { count: 5 } })
    expect(w.findAll('li')).toHaveLength(5)
    expect(w.find('li.short-list__faded').exists()).toBe(false)
    expect(w.find('button').exists()).toBe(false)
  })
})

describe('SectionNav', () => {
  const sections = [
    { id: 'part-a', label: 'Part A' },
    { id: 'part-b', label: 'Part B' },
  ]
  const Page = defineComponent(() => () => [
    h(SectionNav, { sections, label: 'Sections of the page' }),
    h('div', { id: 'part-a' }, [h('section', [h('h2', 'Part A')])]),
    h('div', { id: 'part-b' }, [h('section', [h('h2', 'Part B')])]),
  ])

  it('is a named navigation with a link per section, the first marked as current', () => {
    const w = mount(Page, { attachTo: document.body })
    expect(w.get('nav').attributes('aria-label')).toBe('Sections of the page')
    const links = w.findAll('a')
    expect(links.map((a) => [a.text(), a.attributes('href')])).toEqual([
      ['Part A', '#part-a'],
      ['Part B', '#part-b'],
    ])
    expect(links[0]!.attributes('aria-current')).toBe('true')
    expect(links[1]!.attributes('aria-current')).toBeUndefined()
    w.unmount()
  })

  it('moves the focus to the heading of the section, marks its link and keeps the address', async () => {
    const w = mount(Page, { attachTo: document.body })
    const before = window.location.href
    await w.findAll('a')[1]!.trigger('click')
    const heading = w.findAll('h2')[1]!.element
    expect(document.activeElement).toBe(heading)
    expect(heading.getAttribute('tabindex')).toBe('-1')
    expect(w.findAll('a')[1]!.attributes('aria-current')).toBe('true')
    expect(window.location.href).toBe(before)
    w.unmount()
  })
})
