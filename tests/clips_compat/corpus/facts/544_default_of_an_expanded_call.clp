(deffunction say (?x) (printout t "[" ?x "]") ?x)
(deftemplate item (slot id) (slot size (default-dynamic (create$ (expand$ (create$ 1 2))))))
(defrule made (go) => (printout t "before" crlf) (assert (item (id 1))) (printout t "after" crlf))
(defrule item (item (id ?id) (size ?size)) => (printout t "item " ?id " " ?size crlf))
