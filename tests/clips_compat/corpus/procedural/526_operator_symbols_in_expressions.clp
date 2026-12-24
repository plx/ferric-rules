; `=`, `:` and `<-` as values and as names of constructs.
(defglobal ?*equals* = = ?*colon*
  = :)

(defgeneric =)

(deffunction describe (?value)
  (switch ?value
    (case = then equals)
    (case : then colon)
    (case <- then arrow)
    (default other)))

(defrule =
  (declare (salience 1))
  =>
  (printout t = " " : " " <- " " M:: " " a:b " " =(+ 1 2) crlf))

(defrule <-
  =>
  (printout t ?*equals* ?*colon* crlf)
  (printout t (describe =) " " (describe :) " " (describe <-) " " (describe a) crlf)
  (printout t (= 1 1) " " (eq = ?*equals*) " " (length$ (create$ : a : b)) crlf)
  (printout t (sym-cat : :) " " (str-cat =?x "|" <-) crlf))
