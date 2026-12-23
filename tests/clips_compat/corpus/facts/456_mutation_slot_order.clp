; A rule's assert evaluates slots in declaration order, whatever order they are
; written in; modify and duplicate evaluate their overrides in written order.
(defglobal ?*n* = 0)
(deffunction next (?name)
  (bind ?*n* (+ ?*n* 1))
  (printout t ?name ?*n* " ")
  ?*n*)
(deftemplate item (slot id) (slot a) (slot b) (multislot c))
(defrule run =>
  (bind ?f (assert (item (c (next c) (next c)) (b (next b)) (id rhs) (a (next a)))))
  (printout t crlf)
  (bind ?g (duplicate ?f (c (next c)) (b (next b)) (id copy) (a (next a))))
  (printout t crlf)
  (modify ?g (b (next b)) (id changed) (c (next c)) (a (next a)))
  (printout t crlf))
(defrule show (declare (salience -1)) (item (id ?i) (a ?a) (b ?b) (c $?c)) =>
  (printout t ?i " a=" ?a " b=" ?b " c=" (implode$ ?c) crlf))
