; `=` and `:` introduce an expression only before a `(`. `=?x` is a symbol.
(deffacts seed
  (key 1)
  (value 1)
  (value =?k)
  (value a:b)
  (value <-)
  (mark a <- 1)
  (sum 3))

(defrule symbol-literal
  (declare (salience 10))
  (key ?k)
  (value ?v&=?k)
  =>
  (printout t "=?k matches " ?v crlf))

(defrule negated-symbol
  (declare (salience 9))
  (key ?k)
  (value ?v&~=?k&~a:b)
  =>
  (printout t "not =?k or a:b " ?v crlf))

(defrule alternatives
  (declare (salience 8))
  (value ?v&=?k|<-|a:b)
  =>
  (printout t "alternative " ?v crlf))

(defrule arrow-in-a-pattern
  (declare (salience 7))
  ?f<-(mark a <- ?n)
  =>
  (printout t "mark " ?n crlf))

(defrule expressions
  (declare (salience 6))
  (key ?k)
  (value ?v&=(+ 0 ?k))
  (value ?w& :(eq ?w ?v))
  (sum = (+ ?k 2))
  (sum ?s&:(> ?s ?k)&~= (+ ?k 1))
  =>
  (printout t "expressions " ?v " " ?w " " ?s crlf))
