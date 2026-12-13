# Testing: https://w3c.github.io/aria/html-aam/#el-input-week

TEST_HTML = "<input id='target' type='week'>"

def test_atspi(atspi, session, inline):
    session.url = inline(TEST_HTML)

    # Spec:
    # If implemented as a textbox:
    # Role: ATK_ROLE_ENTRY
    # States: ATK_STATE_SINGLE_LINE
    # Object attributes: text-input-type:week
    # If implemented as a date picker:
    # Role: ATK_ROLE_DATE_EDITOR

    node = atspi.find_node("target", session.url)
    if atspi.Accessible.get_role(node) == atspi.Role.ENTRY:
        assert "STATE_SINGLE_LINE" in atspi.get_state_list_helper(node)
        assert "text-input-type:week" in atspi.Accessible.get_attributes_as_array(node)
    else:
        assert atspi.Accessible.get_role(node) == atspi.Role.DATE_EDITOR

# def test_axapi(axapi, session, inline):
#     session.url = inline(TEST_HTML)
#
#     # Spec:
#     # AXRole: AXTextField
#     # AXSubrole: (nil)
#     # AXRoleDescription: "text field"

# def test_ia2(ia2, session, inline):
#     session.url = inline(TEST_HTML)
#
#     # Spec:
#     # Role: IA2_ROLE_DATE_EDITOR
#     # Object attributes: text-input-type:week

# def test_uia(uia, session, inline):
#     session.url = inline(TEST_HTML)
#
#     # Spec:
#     # Depends on UI design of implementation. The UI in Windows 10 Edge, for Example, is a composite of multiple spinners.
