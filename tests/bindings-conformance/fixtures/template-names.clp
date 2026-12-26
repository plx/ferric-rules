; MAIN sees neither template of A. Only the declaration of `record` names the module.
(defmodule A)
(deftemplate note (slot value))
(deftemplate A::record (slot value))
