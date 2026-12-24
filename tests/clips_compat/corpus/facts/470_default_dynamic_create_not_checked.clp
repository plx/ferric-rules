; The default is never used, and CLIPS does not look into create$ at load.
(deftemplate item
  (slot id)
  (multislot tags (allowed-symbols a) (cardinality 0 1) (default-dynamic (create$ z z))))
(defrule make => (assert (item (id 1) (tags a))))
(defrule show (item (id ?i) (tags $?t)) => (printout t "item " ?i " " ?t crlf))
