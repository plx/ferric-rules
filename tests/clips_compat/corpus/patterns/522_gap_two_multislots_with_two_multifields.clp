; Slot `m` has to end in `2`. With two multifields in each slot, CLIPS 6.30 ignores
; the fields after the `2`. With one in either slot, it does not.
(deftemplate item (slot id) (multislot n) (multislot m))

(deffacts seed
  (item (id a) (n) (m 5 2))
  (item (id b) (n) (m 5 2 1))
  (item (id c) (n x) (m 2 1 1)))

(defrule two-in-each
  (declare (salience 3))
  (item (id ?id) (n $?a $?b) (m $?c $?d 2))
  =>
  (printout t "two in each " ?id " " ?a ?b ?c ?d crlf))

(defrule one-in-the-first
  (declare (salience 2))
  (item (id ?id) (n $?a) (m $?c $?d 2))
  =>
  (printout t "one in the first " ?id " " ?a ?c ?d crlf))

(defrule one-in-the-second
  (declare (salience 1))
  (item (id ?id) (n $?a $?b) (m $?c 2))
  =>
  (printout t "one in the second " ?id " " ?a ?b ?c crlf))
