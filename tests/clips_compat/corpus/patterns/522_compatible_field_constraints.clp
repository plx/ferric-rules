; Fields that look like a conflict or a mixture, and are none to CLIPS.
(deftemplate item (slot color (allowed-symbols red blue)) (multislot tags))

(deffacts seed
  (r 1)
  (r a)
  (r c)
  (r 3)
  (m x y)
  (keep x y)
  (item (color red) (tags 1 2)))

(defrule one-alternative
  (declare (salience 9))
  (r ?x&a&b|c)
  =>
  (printout t "one alternative " ?x crlf))

(defrule repeated-negation
  (declare (salience 8))
  (r ?x&~1&~1&~a)
  =>
  (printout t "repeated negation " ?x crlf))

(defrule predicate-and-literal
  (declare (salience 7))
  (not (r ?x&:(integerp ?x)&zz))
  =>
  (printout t "predicate and literal" crlf))

(defrule multifield-predicate
  (declare (salience 6))
  (m $?x&:(> (length$ ?x) 1))
  =>
  (printout t "multifield predicate " ?x crlf))

(defrule multifield-variable
  (declare (salience 5))
  (keep $?x)
  (m $?y&$?x)
  (item (tags $?z&~$?x))
  =>
  (printout t "multifield variables " ?y " " ?z crlf))

(defrule return-values
  (declare (salience 4))
  (r ?x&=(+ 1 2))
  (m ?y&=(nth$ 1 (create$ x y)) ?)
  =>
  (printout t "return values " ?x " " ?y crlf))

(defrule other-types
  (declare (salience 3))
  (item (color ?c&~blue))
  (not (item (color ~red&~blue)))
  =>
  (printout t "other types " ?c crlf))
