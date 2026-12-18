import SwiftUI

/// A row of choices with a thumb that slides to the picked one. The thumb moves in the click's own frame; what the
/// choice shows is built on the next pass, so a heavy view never holds the thumb back.
struct Segments<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(value: Value, title: String)]
    @Namespace private var thumb
    @State private var picked: Value?

    var body: some View {
        let current = picked ?? selection
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                let isOn = option.value == current
                Button {
                    withMotion(Motion.thumb) { picked = option.value }
                    afterThisFrame { selection = option.value }
                } label: {
                    Text(option.title)
                        .font(.system(size: 13, weight: isOn ? .medium : .regular))
                        .foregroundStyle(isOn ? Ink.label : Ink.secondary)
                        .padding(.horizontal, 12)
                        .frame(height: 26)
                        .background {
                            if isOn {
                                RoundedRectangle(cornerRadius: 6, style: .continuous)
                                    .fill(Ink.thumb)
                                    .shadow(color: .black.opacity(0.16), radius: 1, y: 1)
                                    .matchedGeometryEffect(id: "thumb", in: thumb)
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isOn ? [.isSelected] : [])
            }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
        .fixedSize()
        .accessibilityElement(children: .contain)
        .onChange(of: selection) { _, value in if picked != value { picked = nil } }
    }
}

/// A menu in a page's bar, drawn as a quiet button: the repo filter, Group.
struct BarMenu<Content: View>: View {
    let title: String
    let symbol: String
    var help: String = ""
    @ViewBuilder var content: () -> Content

    var body: some View {
        Menu(content: content) {
            Label(title, systemImage: symbol).labelStyle(.titleAndIcon)
        }
        .menuStyle(.button)
        .buttonStyle(.secondary)
        .menuIndicator(.hidden)
        .fixedSize()
        .help(help)
    }
}
