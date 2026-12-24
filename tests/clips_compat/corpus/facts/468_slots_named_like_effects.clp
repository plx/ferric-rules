;; Slots and an ordered relation may have the names of fact effects. Their
;; values are still ordinary expressions.
;; Level: boundary
;; Covers: assert, modify, duplicate, slot names, expression operands
(deftemplate item (slot modify) (multislot assert) (slot id))
(deffacts items (item (modify 1) (assert a b) (id 1)))
(defrule change
  ?f <- (item (modify 1) (id ?id))
  =>
  (bind ?g (modify ?f (modify (+ ?id 1)) (assert (create$ x y) (* 2 3))))
  (duplicate ?g (assert) (id (length$ (create$ 1 2))))
  (assert (duplicate (+ 1 1) (sym-cat a b))))
(defrule show-item
  (declare (salience -1))
  (item (modify ?m) (assert $?a) (id ?id))
  =>
  (printout t ?id ": " ?m " " ?a crlf))
(defrule show-ordered (declare (salience -2)) (duplicate $?fields) => (printout t ?fields crlf))
