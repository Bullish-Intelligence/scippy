 import sys
#^ definition scippy python workspace . c/
#  kind Module
#  display_name c
#       ^^^ reference scippy python python-stdlib typeshed-4ffed0c5d617 sys/
 
 if sys.argv:
#   ^^^ reference scippy python python-stdlib typeshed-4ffed0c5d617 sys/
#       ^^^^ reference scippy python python-stdlib typeshed-4ffed0c5d617 sys/argv.
     from a import f
#         ^ reference scippy python workspace . a/
#                  ^ reference scippy python workspace . a/f().
 #                 ^ reference scippy python workspace . a/f().
 else:
     from b import f
#         ^ reference scippy python workspace . b/
#                  ^ reference scippy python workspace . b/f().
 #                 ^ reference scippy python workspace . b/f().
 
 value = f()
#^^^^^ definition scippy python workspace . c/value.
#      kind Variable
#      display_name value
 
